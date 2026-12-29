#!/usr/bin/env node
/**
 * Standalone Node VM regression tests for #182 HTTP 409 assignee preservation.
 *
 * Usage:
 *   node scripts/test_v024_409_assignee.mjs [--html <path>]
 *
 * Defaults --html to web/team.html relative to repo root.
 * Extracts real functions verbatim from the HTML and uses a browser-faithful <select> mock
 * (setting .value to an absent <option> resets to '' just like real browsers).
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

function extractFunction(src, name) {
  const re = new RegExp(`(?:^|\\n)[ \\t]*(function\\s+${name}\\s*\\()`);
  const match = re.exec(src);
  if (!match) throw new Error(`Function not found: ${name}`);
  const start = match.index + match[0].indexOf('function');
  const openParen = src.indexOf('(', start);
  const closeParen = findMatchingDelimiter(src, openParen, '(', ')');
  const openBrace = src.indexOf('{', closeParen + 1);
  const endBrace = findMatchingDelimiter(src, openBrace, '{', '}');
  return src.slice(start, endBrace + 1);
}

function extractConstDecl(src, name, openCh, closeCh) {
  const re = new RegExp(`(?:^|\\n)[ \\t]*(const\\s+${name}\\s*=)`);
  const match = re.exec(src);
  if (!match) throw new Error(`Const declaration not found: ${name}`);
  const start = match.index + match[0].indexOf('const');
  const openIdx = src.indexOf(openCh, start);
  const endIdx = findMatchingDelimiter(src, openIdx, openCh, closeCh);
  const semi = src[endIdx + 1] === ';' ? endIdx + 2 : endIdx + 1;
  return src.slice(start, semi);
}

function extractConstArrow(src, name) {
  const re = new RegExp(`(?:^|\\n)[ \\t]*(const\\s+${name}\\s*=)`);
  const match = re.exec(src);
  if (!match) throw new Error(`Const arrow not found: ${name}`);
  const start = match.index + match[0].indexOf('const');
  const openBrace = src.indexOf('{', start);
  const endBrace = findMatchingDelimiter(src, openBrace, '{', '}');
  const semi = src[endBrace + 1] === ';' ? endBrace + 2 : endBrace + 1;
  return src.slice(start, semi);
}

function decodeHtml(str) {
  return String(str || '')
    .replace(/&lt;/g, '<')
    .replace(/&gt;/g, '>')
    .replace(/&quot;/g, '"')
    .replace(/&#39;/g, "'")
    .replace(/&amp;/g, '&');
}

function createFakeSelect(initialHtml = '') {
  const el = {
    tagName: 'SELECT',
    _options: [],
    _html: '',
    _value: '',
    hidden: false,
    textContent: '',
    get options() {
      return this._options.slice();
    },
    get innerHTML() {
      return this._html;
    },
    set innerHTML(html) {
      this._html = String(html ?? '');
      const opts = [];
      const re = /<option\b([^>]*)>([\s\S]*?)<\/option>/gi;
      let m;
      while ((m = re.exec(this._html)) !== null) {
        const attrs = m[1] || '';
        const text = decodeHtml(m[2] || '');
        const vmMatch = /\bvalue\s*=\s*"([^"]*)"/i.exec(attrs) || /\bvalue\s*=\s*'([^']*)'/i.exec(attrs);
        const value = vmMatch ? decodeHtml(vmMatch[1]) : text;
        const selected = /\bselected(?:\s*=|\b)/i.test(attrs);
        opts.push({ value, text, selected });
      }
      this._options = opts;
      // Browser-faithful selection after innerHTML replacement
      let picked = null;
      for (const opt of opts) {
        if (opt.selected) picked = opt.value;
      }
      if (picked === null) picked = opts.length > 0 ? opts[0].value : '';
      this._value = picked;
    },
    get value() {
      return this._value;
    },
    set value(v) {
      const target = String(v ?? '');
      const hit = this._options.find(opt => opt.value === target);
      if (hit) {
        this._value = hit.value;
        for (const opt of this._options) opt.selected = opt === hit;
      } else {
        // Real browser behavior: assigning a value not present in <option> list clears .value to ''
        this._value = '';
        for (const opt of this._options) opt.selected = false;
      }
    },
  };
  if (initialHtml) el.innerHTML = initialHtml;
  return el;
}

function createFakeInput(initialValue = '') {
  return {
    tagName: 'INPUT',
    value: String(initialValue),
    hidden: false,
    textContent: '',
  };
}

function buildHarness(html) {
  const fnNames = [
    'esc',
    'fmtHumanId',
    'parseList',
    'isHumanAssignedTask',
    'getActiveHumanPeople',
    'getActiveAgentAssignees',
    'getTaskAssigneeValue',
    'parseAssigneeSelection',
    'buildAssigneePatchPayload',
    'buildAssigneeSelectOptionsHtml',
    'fmtIsoInput',
    'parseIsoDateMs',
  ];
  const fnCode = fnNames.map(n => extractFunction(html, n)).join('\n\n');
  const taskFormFieldsCode = extractConstDecl(html, 'TASK_FORM_FIELDS', '[', ']');
  const snapshotCode = extractConstArrow(html, 'snapshotTaskBaseline');
  const conflictReloadCode = extractConstArrow(html, 'handleTaskConflictReload');
  const showErrCode = extractConstArrow(html, 'showInlineTaskErr');

  return {
    fnCode,
    taskFormFieldsCode,
    snapshotCode,
    conflictReloadCode,
    showErrCode,
  };
}

function createScenarioEnv(extracted, opts) {
  const state = {
    projectId: opts.projectId || 'proj-1',
    people: structuredClone(opts.people || []),
    projectParticipants: structuredClone(opts.projectParticipants || []),
    devices: structuredClone(opts.devices || []),
    tasks: structuredClone([opts.initialTask]),
  };
  const t = structuredClone(opts.initialTask);
  const toasts = [];
  const uxiAcItems = [];
  let refreshCount = 0;

  const elements = new Map();
  const fieldIds = [
    'itTitle', 'itStart', 'itDue', 'itDeps', 'itParent', 'itAssignee',
    'itPrio', 'itDesc', 'itSpecPath', 'itSpecUrl', 'itIssueNum', 'itIssueUrl',
  ];
  for (const id of fieldIds) {
    elements.set(id, id === 'itAssignee' ? createFakeSelect('') : createFakeInput(''));
  }
  elements.set('taskSaveInlineErr', { hidden: true, textContent: '' });
  elements.set('inspTitle', { textContent: '' });

  const document = {
    getElementById(id) {
      return elements.get(id) || null;
    },
  };

  const apiCalls = [];
  const ctxObj = {
    console,
    Date,
    Number,
    String,
    Boolean,
    Array,
    Object,
    Set,
    Map,
    JSON,
    RegExp,
    isFinite,
    isNaN,
    state,
    t,
    document,
    uxiAcItems,
    toasts,
    apiCalls,
    toast(msg, tone) { toasts.push({ msg: String(msg), tone }); },
    uxiRefreshChecklist() {},
    async refreshAll() {
      refreshCount += 1;
      if (typeof opts.onRefresh === 'function') opts.onRefresh(state, refreshCount);
    },
    async api(url, init) {
      const body = init && init.body ? JSON.parse(init.body) : null;
      apiCalls.push({ url, method: init && init.method, body });
      return opts.onApi(url, init, body, state, apiCalls.length);
    },
  };
  ctxObj.globalThis = ctxObj;
  const ctx = vm.createContext(ctxObj);

  const script = `
    ${extracted.fnCode}
    ${extracted.showErrCode}
    ${extracted.taskFormFieldsCode}
    ${extracted.snapshotCode}
    let formBaseline = snapshotTaskBaseline(t);
    const buildTaskPatchBody = payload => (
      t.version !== undefined && t.version !== null && Number.isFinite(Number(t.version))
        ? { ...payload, expected_version: Number(t.version) }
        : payload
    );
    ${extracted.conflictReloadCode}

    function populateFormFromTask(tk) {
      const snap = snapshotTaskBaseline(tk);
      for (const f of TASK_FORM_FIELDS) {
        const el = document.getElementById(f.id);
        if (!el) continue;
        if (f.id === 'itAssignee') {
          el.innerHTML = buildAssigneeSelectOptionsHtml(
            tk.project_id || state.projectId,
            snap[f.key],
            { unassignedLabel: '담당 없음' }
          );
        }
        el.value = snap[f.key];
      }
      formBaseline = snap;
    }

    async function saveInspector() {
      showInlineTaskErr('taskSaveInlineErr', '');
      try {
        const deps = document.getElementById('itDeps').value.split(',').map(s => s.trim()).filter(Boolean);
        const assigneePatch = buildAssigneePatchPayload(document.getElementById('itAssignee').value);
        const r = await api('/api/tasks/' + encodeURIComponent(t.task_id), {
          method: 'PATCH',
          body: JSON.stringify(buildTaskPatchBody({
            title: document.getElementById('itTitle').value.trim(),
            start_at: parseIsoDateMs(document.getElementById('itStart').value, false),
            due_at: parseIsoDateMs(document.getElementById('itDue').value, true),
            depends_on: deps,
            parent_task_id: document.getElementById('itParent').value.trim() || null,
            ...assigneePatch,
            priority: document.getElementById('itPrio').value,
            description: document.getElementById('itDesc').value.trim(),
            spec_path: document.getElementById('itSpecPath').value.trim() || null,
            spec_url: document.getElementById('itSpecUrl').value.trim() || null,
            issue_number: document.getElementById('itIssueNum').value ? Number(document.getElementById('itIssueNum').value) : null,
            issue_url: document.getElementById('itIssueUrl').value.trim() || null
          }))
        });
        if (r && typeof r === 'object' && r.version !== undefined && r.version !== null) {
          t.version = r.version;
        }
        return { ok: true, result: r };
      } catch (err) {
        if (err && err.status === 409) {
          await handleTaskConflictReload('taskSaveInlineErr');
          return { ok: false, conflict: true };
        }
        throw err;
      }
    }

    populateFormFromTask(t);
    globalThis.getTaskAssigneeValue = getTaskAssigneeValue;
    globalThis.buildAssigneeSelectOptionsHtml = buildAssigneeSelectOptionsHtml;
    globalThis.buildAssigneePatchPayload = buildAssigneePatchPayload;
    globalThis.handleTaskConflictReload = handleTaskConflictReload;
    globalThis.TASK_FORM_FIELDS = TASK_FORM_FIELDS;
    globalThis.saveInspector = saveInspector;
  `;

  vm.runInContext(script, ctx, { filename: 'extracted-409-assignee.js' });
  return { ctx, state, t, elements, toasts, apiCalls };
}

function make409() {
  const err = new Error('version conflict');
  err.status = 409;
  return err;
}

function basePeople() {
  return [{ person_id: 'p-minji', display_name: '민지', status: 'active' }];
}

function baseParticipants(ids = ['claude']) {
  return ids.map(id => ({ project_id: 'proj-1', peer_id: id, display_name: id, host: 'Mac' }));
}

function makeTask(overrides = {}) {
  return {
    task_id: 'task-182',
    project_id: 'proj-1',
    title: '결제 API 수정',
    description: '초기 설명',
    priority: 'P1',
    depends_on: [],
    parent_task_id: '',
    spec_path: '',
    spec_url: '',
    issue_number: null,
    issue_url: '',
    assignee_kind: null,
    assignee_id: null,
    assignee_person_id: null,
    version: 1,
    ...overrides,
  };
}

async function run() {
  const { htmlPath } = parseArgs(process.argv.slice(2));
  const html = fs.readFileSync(htmlPath, 'utf8');
  const extracted = buildHarness(html);

  let passed = 0;
  async function test(name, fn) {
    await fn();
    passed += 1;
    console.log(`PASS ${name}`);
  }

  // Scenario 1: unassigned -> agent:claude
  await test('scenario 1: unassigned -> agent:claude preserved on 409', async () => {
    const env = createScenarioEnv(extracted, {
      initialTask: makeTask(),
      people: basePeople(),
      projectParticipants: baseParticipants(['claude']),
      onRefresh(state) {
        state.tasks = [makeTask({ version: 2, assignee_kind: 'agent', assignee_id: 'claude' })];
      },
      onApi(_url, _init, body, _state, callNo) {
        if (callNo === 1) throw make409();
        return { version: 3, saved: body };
      },
    });
    env.elements.get('itTitle').value = '내 제목 수정';
    const r1 = await env.ctx.saveInspector();
    assert.equal(r1.ok, false);
    assert.equal(r1.conflict, true);
    assert.equal(env.elements.get('itAssignee').value, 'agent:claude');
    assert.equal(env.elements.get('itTitle').value, '내 제목 수정');
    assert.equal(env.elements.get('taskSaveInlineErr').textContent, '그사이 바뀌었어요');

    const r2 = await env.ctx.saveInspector();
    assert.equal(r2.ok, true);
    assert.equal(env.apiCalls[1].body.expected_version, 2);
    assert.equal(env.apiCalls[1].body.assignee_kind, 'agent');
    assert.equal(env.apiCalls[1].body.assignee_id, 'claude');
    assert.equal('assignee_person_id' in env.apiCalls[1].body, false);
  });

  // Scenario 2: claude -> gemini (both stale options and fresh options)
  await test('scenario 2: agent:claude -> agent:gemini with stale options rebuilt + fresh options', async () => {
    // 2a: stale options (gemini NOT in initial <select>, added during refresh)
    const stale = createScenarioEnv(extracted, {
      initialTask: makeTask({ assignee_kind: 'agent', assignee_id: 'claude' }),
      people: basePeople(),
      projectParticipants: baseParticipants(['claude']),
      onRefresh(state) {
        state.projectParticipants = baseParticipants(['claude', 'gemini']);
        state.tasks = [makeTask({ version: 2, assignee_kind: 'agent', assignee_id: 'gemini' })];
      },
      onApi(_url, _init, body, _state, callNo) {
        if (callNo === 1) throw make409();
        return { version: 3, saved: body };
      },
    });
    assert.equal(stale.elements.get('itAssignee').options.some(o => o.value === 'agent:gemini'), false);
    const r1 = await stale.ctx.saveInspector();
    assert.equal(r1.conflict, true);
    assert.equal(stale.elements.get('itAssignee').value, 'agent:gemini');
    assert.equal(stale.elements.get('itAssignee').options.some(o => o.value === 'agent:gemini'), true);
    const r2 = await stale.ctx.saveInspector();
    assert.equal(r2.ok, true);
    assert.equal(stale.apiCalls[1].body.assignee_id, 'gemini');

    // 2b: fresh options (gemini already present) + removed/unknown fallback option
    const fresh = createScenarioEnv(extracted, {
      initialTask: makeTask({ assignee_kind: 'agent', assignee_id: 'claude' }),
      people: basePeople(),
      projectParticipants: baseParticipants(['claude', 'gemini']),
      onRefresh(state) {
        state.tasks = [makeTask({ version: 2, assignee_kind: 'agent', assignee_id: 'ghost-agent' })];
      },
      onApi(_url, _init, body, _state, callNo) {
        if (callNo === 1) throw make409();
        return { version: 3, saved: body };
      },
    });
    await fresh.ctx.saveInspector();
    assert.equal(fresh.elements.get('itAssignee').value, 'agent:ghost-agent');
  });

  // Scenario 3: unassigned -> human:owner
  await test('scenario 3: unassigned -> human:owner preserved on 409', async () => {
    const env = createScenarioEnv(extracted, {
      initialTask: makeTask(),
      people: basePeople(),
      projectParticipants: baseParticipants(['claude']),
      onRefresh(state) {
        state.tasks = [makeTask({ version: 2, assignee_kind: 'human', assignee_person_id: 'owner' })];
      },
      onApi(_url, _init, body, _state, callNo) {
        if (callNo === 1) throw make409();
        return { version: 3, saved: body };
      },
    });
    env.elements.get('itDesc').value = '내가 고친 설명';
    await env.ctx.saveInspector();
    assert.equal(env.elements.get('itAssignee').value, 'human:owner');
    assert.equal(env.elements.get('itDesc').value, '내가 고친 설명');

    const r2 = await env.ctx.saveInspector();
    assert.equal(r2.ok, true);
    assert.equal(env.apiCalls[1].body.assignee_kind, 'human');
    assert.equal(env.apiCalls[1].body.assignee_person_id, 'owner');
    assert.equal('assignee_id' in env.apiCalls[1].body, false);
  });

  // Scenario 4: agent:claude -> human:p-minji (newly added invited person)
  await test('scenario 4: agent:claude -> human:p-minji preserved on 409', async () => {
    const env = createScenarioEnv(extracted, {
      initialTask: makeTask({ assignee_kind: 'agent', assignee_id: 'claude' }),
      people: [],
      projectParticipants: baseParticipants(['claude']),
      onRefresh(state) {
        state.people = basePeople();
        state.tasks = [makeTask({ version: 2, assignee_kind: 'human', assignee_person_id: 'p-minji' })];
      },
      onApi(_url, _init, body, _state, callNo) {
        if (callNo === 1) throw make409();
        return { version: 3, saved: body };
      },
    });
    await env.ctx.saveInspector();
    assert.equal(env.elements.get('itAssignee').value, 'human:p-minji');

    const r2 = await env.ctx.saveInspector();
    assert.equal(r2.ok, true);
    assert.equal(env.apiCalls[1].body.expected_version, 2);
    assert.equal(env.apiCalls[1].body.assignee_kind, 'human');
    assert.equal(env.apiCalls[1].body.assignee_person_id, 'p-minji');
    assert.equal('assignee_id' in env.apiCalls[1].body, false);
  });

  // Scenario 5: dirty assignee edit preserved
  await test('scenario 5: dirty assignee edit preserved across 409 reload', async () => {
    const env = createScenarioEnv(extracted, {
      initialTask: makeTask({ assignee_kind: 'agent', assignee_id: 'claude' }),
      people: basePeople(),
      projectParticipants: baseParticipants(['claude']),
      onRefresh(state) {
        state.tasks = [makeTask({ version: 2, title: '서버에서 바뀐 제목', assignee_kind: 'agent', assignee_id: 'claude' })];
      },
      onApi(_url, _init, body, _state, callNo) {
        if (callNo === 1) throw make409();
        return { version: 3, saved: body };
      },
    });
    env.elements.get('itAssignee').value = 'human:p-minji';
    assert.equal(env.elements.get('itAssignee').value, 'human:p-minji');

    await env.ctx.saveInspector();
    assert.equal(env.elements.get('itTitle').value, '서버에서 바뀐 제목');
    assert.equal(env.elements.get('itAssignee').value, 'human:p-minji');

    const r2 = await env.ctx.saveInspector();
    assert.equal(r2.ok, true);
    assert.equal(env.apiCalls[1].body.assignee_kind, 'human');
    assert.equal(env.apiCalls[1].body.assignee_person_id, 'p-minji');
  });

  // Scenario 6: dirty explicit unassign preserved
  await test('scenario 6: dirty explicit unassign preserved across 409 reload', async () => {
    const env = createScenarioEnv(extracted, {
      initialTask: makeTask({ assignee_kind: 'agent', assignee_id: 'claude' }),
      people: basePeople(),
      projectParticipants: baseParticipants(['claude']),
      onRefresh(state) {
        state.tasks = [makeTask({ version: 2, description: '서버 설명 변경', assignee_kind: 'agent', assignee_id: 'claude' })];
      },
      onApi(_url, _init, body, _state, callNo) {
        if (callNo === 1) throw make409();
        return { version: 3, saved: body };
      },
    });
    env.elements.get('itAssignee').value = '';
    assert.equal(env.elements.get('itAssignee').value, '');

    await env.ctx.saveInspector();
    assert.equal(env.elements.get('itDesc').value, '서버 설명 변경');
    assert.equal(env.elements.get('itAssignee').value, '');

    const r2 = await env.ctx.saveInspector();
    assert.equal(r2.ok, true);
    assert.equal(env.apiCalls[1].body.assignee_kind, null);
    assert.equal(env.apiCalls[1].body.assignee_id, null);
    assert.equal(env.apiCalls[1].body.assignee_person_id, null);
  });

  // Scenario 7: 1st Save 409 -> "그사이 바뀌었어요" -> 2nd Save 200
  await test('scenario 7: 1st Save 409 -> "그사이 바뀌었어요" -> 2nd Save 200', async () => {
    const env = createScenarioEnv(extracted, {
      initialTask: makeTask({ version: 5, assignee_kind: 'agent', assignee_id: 'claude' }),
      people: basePeople(),
      projectParticipants: baseParticipants(['claude', 'gemini']),
      onRefresh(state) {
        state.tasks = [makeTask({ version: 6, title: '최신 서버 제목', assignee_kind: 'agent', assignee_id: 'gemini' })];
      },
      onApi(_url, _init, body, _state, callNo) {
        if (callNo === 1) {
          assert.equal(body.expected_version, 5);
          throw make409();
        }
        assert.equal(body.expected_version, 6);
        assert.equal(body.assignee_kind, 'agent');
        assert.equal(body.assignee_id, 'gemini');
        return { version: 7, ok: true };
      },
    });
    const first = await env.ctx.saveInspector();
    assert.equal(first.ok, false);
    assert.equal(first.conflict, true);
    assert.equal(env.elements.get('taskSaveInlineErr').hidden, false);
    assert.equal(env.elements.get('taskSaveInlineErr').textContent, '그사이 바뀌었어요');
    assert.equal(env.toasts.some(x => x.msg.includes('그사이 바뀌었어요') && x.tone === 'warn'), true);
    assert.equal(env.elements.get('itAssignee').value, 'agent:gemini');

    const second = await env.ctx.saveInspector();
    assert.equal(second.ok, true);
    assert.equal(env.elements.get('taskSaveInlineErr').hidden, true);
    assert.equal(env.t.version, 7);
    assert.equal(env.apiCalls.length, 2);
  });

  console.log(`ALL_V024_409_ASSIGNEE_TESTS_PASS (${passed} checks, html=${htmlPath})`);
}

run().catch(err => {
  console.error(err);
  process.exit(1);
});
