#!/usr/bin/env node
// Zero-dependency Node + Headless Chrome rule test for v0.2.8 Item 11.
// Loads any web/team.html (pass --html <path>) against a fixed synthetic fixture covering:
//   - late milestone
//   - blocked task, verifying PR task, running tasks across 2 areas & 2 computers
//   - unassigned queued task (for "맡은 쪽 없는 할일 N개")
//   - cancelled task (must NOT leak into filtered task lists)
//   - silent device & online device
//   - decision (needs_human)
//   - PR (open, CI failing)
//   - invited person
// Checks (on both 1440x900 desktop and 390x844 mobile):
//   Existing:
//     - No raw IDs (mcp-, PER-, T-01, THR-) in visible text outside copy-ID controls / code blocks / hidden attrs.
//     - Single 5-tab top nav (홈, 목표·일정, 할일, 결정, 팀), no #iconRail, no #opsToolsMenu.
//     - Decisions view exposes exactly 2 mode buttons (확인할 일, 대화).
//     - Key counts, statuses, and item names carry data-ref or data-noref="..." (or data-list / data-noref-check).
//     - Zero uncaught page_errors.
//   Item 11 behavioral checks (R3 review item 6):
//     ① Back-navigation & inspector close:
//        - 할일 -> task 1 -> task 2 -> history.back() (task 1 open) -> history.back() (inspector CLOSED, list visible).
//        - PR row, 컴퓨터, 영역, 목표 row, Home 프로젝트 card: click -> history.back() -> inspector CLOSED.
//     ② Count == opened list count & filter integrity:
//        - Home "맡은 쪽 없는 할일 N개" click -> list count == N, URL hash has unassigned filter, no cancelled task.
//        - Project card "N 하는 중" click -> list count == N, no cancelled task.
//        - Computer inspector "할일 보드 ↗" click -> filtered to that computer's tasks, no cancelled task.
//        - Area inspector "할일 보드 ↗" click -> filtered to that area's tasks, no cancelled task.
//     ③ "parent-hit" clickability:
//        - Any visible element marked data-noref="parent-hit" MUST have an interactive ancestor
//          (button, a[href], or [data-ref]/[data-list]/[data-hm-kpi]/[onclick]/role=button|link).
//   듀엣2 item 다 checks (R4):
//     ④ "막힌 까닭이 상세에 나오는지":
//        - T-01 block_reason visible on Home matches T-01 task inspector on both desktop & mobile.
//     ⑤ "커밋 늦음 숫자와 목록":
//        - Project inspector "커밋 늦음 N" chip matches drifted area count (1, not behind_main=2),
//          clicking opens Areas view with exactly N area cards/rows (never "등록된 작업 영역(Area)이 없습니다"),
//          and an empty filtered result shows "조건에 맞는 영역이 없어요" with a working clear button.
//   UX Round-1 checks:
//     ⑥ ".hm-kpi-grid height > 60px & all 4 numbers visible" + ".room-shell composer overflow":
//        - At 1024x768, 1440x900, and 1920x1080 on Home (#tab=portfolio) with overflowing .main-scroll,
//          .hm-kpi-grid rect height > 60px and all 4 .k-val elements have height > 10px and are not clipped.
//        - At 1280x800, 1440x900, and 1920x1080 (excluding 1024x768 where <=1100px is single-column height:auto)
//          on 결정 -> 대화 (#tab=threads, room mode, thread selected), mainView.scrollHeight <= mainView.clientHeight + 1
//          and .room-composer-wrap bottom <= mainView bottom + 1.
//     ⑦ "title weight >= 600, reason weight <= 500, distinct colors":
//        - On Home (home) and Decisions (decisions-inbox), inspect .hm-inbox-row / .hm-ms-row / .hm-person-row
//          titles (.hm-inbox-title, .hm-ms-title, .hm-person-name or .pt-ref-title) vs reasons (.hm-inbox-reason, .pt-ref-block).
//     ⑧ "0 browser-default unstyled buttons in light & dark themes":
//        - Across the 5 main views + inspectors in both light and dark themes (data-theme),
//          flag any visible <button> with Chromium default buttonface, outset gray border, or unstyled appearance:button.
// Prints exact offender list and exits non-zero on failure.

import { spawn } from 'node:child_process';
import { existsSync, mkdtempSync, readdirSync, readFileSync, rmSync } from 'node:fs';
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
  const areaCoreId = 'area-core';
  const areaUiId = 'area-ui';
  const lateMsId = 'ms-late-01';
  const blockedTaskId = 'T-01';
  const prTaskId = 'T-02';
  const runTaskId = 'T-03';
  const unassignedTaskId = 'T-04';
  const uiRunTaskId = 'T-05';
  const cancelledTaskId = 'T-06';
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
      active_tasks: 5,
      blocked_tasks: 1,
      open_prs: 1,
      drift_count: 1,
      needs_human: 1,
      inbox_count: 3,
    },
    summary: {
      task_total: 5,
      task_done: 0,
      task_running: 2,
      task_live_running: 2,
      task_blocked: 1,
      open_pr_count: 1,
      drift_count: 1,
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
    task_count: 5,
    done_count: 0,
    blocked_count: 1,
    created_at: now - 20 * DAY,
    updated_at: now - 1 * HOUR,
  };

  const areaCore = {
    area_id: areaCoreId,
    project_id: projectId,
    name: '결제 코어',
    path_prefix: 'src/billing/',
    owner_host_id: onlineHostId,
    owner_name: '맥북 프로',
    branch: 'feat/billing-core',
    drift_count: 1,
    drift_commits: 1,
    behind_main: 2,
    last_commit_at: now - 25 * MIN,
    status: 'active',
    active_task_count: 4,
    open_pr_count: 1,
  };

  const areaUi = {
    area_id: areaUiId,
    project_id: projectId,
    name: '화면 디자인',
    path_prefix: 'web/',
    owner_host_id: onlineHostId,
    owner_name: '맥북 프로',
    branch: 'feat/ui-polish',
    drift_count: 0,
    drift_commits: 0,
    behind_main: 0,
    last_commit_at: now - 15 * MIN,
    status: 'active',
    active_task_count: 1,
    open_pr_count: 0,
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
    area_id: areaCoreId,
    title: '웹훅 재시도 오류 수정',
    description: '외부 샌드박스 키가 없어 재현이 막혀 있습니다.',
    status: 'blocked',
    priority: 'P1',
    block_reason: '이전할 서버 비밀번호가 없음',
    host_id: silentHostId,
    assignee_id: silentHostId,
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
    area_id: areaCoreId,
    title: '영수증 PDF 내보내기',
    description: 'PR #42 CI 검사 실패 확인 필요',
    status: 'verifying',
    priority: 'P1',
    host_id: onlineHostId,
    assignee_id: onlineHostId,
    assignee_host_id: onlineHostId,
    assignee_name: '맥북 프로',
    assignee_person_id: null,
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
    area_id: areaCoreId,
    title: '정산 집계 쿼리 최적화',
    description: '인덱스 적용 후 속도 측정 중',
    status: 'running',
    priority: 'P2',
    host_id: onlineHostId,
    assignee_id: onlineHostId,
    assignee_host_id: onlineHostId,
    assignee_name: '맥북 프로',
    assignee_person_id: null,
    pr_number: null,
    branch: 'perf/settlement-query',
    created_at: now - 2 * DAY,
    updated_at: now - 2 * MIN,
  };

  const unassignedTask = {
    task_id: unassignedTaskId,
    project_id: projectId,
    milestone_id: lateMsId,
    area_id: areaCoreId,
    title: '알림 설정 API 스키마 작성',
    description: '아직 담당 기기가 정해지지 않은 대기 작업',
    status: 'queued',
    priority: 'P2',
    host_id: null,
    assignee_id: null,
    assignee_host_id: null,
    assignee_name: '',
    assignee_person_id: null,
    pr_number: null,
    branch: 'feat/notify-schema',
    created_at: now - 1 * DAY,
    updated_at: now - 30 * MIN,
  };

  const uiRunningTask = {
    task_id: uiRunTaskId,
    project_id: projectId,
    milestone_id: lateMsId,
    area_id: areaUiId,
    title: '모바일 헤더 여백 정리',
    description: '다른 영역 진행 중 작업(영역·컴퓨터 필터 구분용)',
    status: 'running',
    priority: 'P3',
    host_id: onlineHostId,
    assignee_id: onlineHostId,
    assignee_host_id: onlineHostId,
    assignee_name: '맥북 프로',
    assignee_person_id: null,
    pr_number: null,
    branch: 'fix/mobile-header-gap',
    created_at: now - 12 * HOUR,
    updated_at: now - 8 * MIN,
  };

  const cancelledTask = {
    task_id: cancelledTaskId,
    project_id: projectId,
    milestone_id: lateMsId,
    area_id: areaCoreId,
    title: '구형 결제 모듈 삭제',
    description: '취소된 작업 — 필터 결과에 섞여 나오면 안 됨',
    status: 'cancelled',
    priority: 'P3',
    host_id: silentHostId,
    assignee_id: silentHostId,
    assignee_host_id: silentHostId,
    assignee_name: '리눅스 워커',
    assignee_person_id: null,
    pr_number: null,
    branch: 'chore/drop-legacy-billing',
    created_at: now - 10 * DAY,
    updated_at: now - 7 * DAY,
  };

  const decisionThread = {
    thread_id: decisionThreadId,
    project_id: projectId,
    task_id: blockedTaskId,
    area_id: areaCoreId,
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
      area_id: areaCoreId,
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

  const inflightSections = [
    { key: 'failing', label: '확인 필요', items: inflightItems },
  ];

  const inflightSummary = {
    total: inflightItems.length,
    open_pr_count: inflightItems.length,
    failing: inflightItems.length,
    need_you: inflightItems.length,
    now_ms: now,
    range: { min_ms: now - 3600000, max_ms: now + 2700000 },
  };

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
      reason: '이전할 서버 비밀번호가 없음',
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
    areas: [areaCore, areaUi],
    devices: [onlineDevice, silentDevice],
    people: [invitedPerson],
    tasks: [blockedTask, prTask, runningTask, unassignedTask, uiRunningTask, cancelledTask],
    threads: [decisionThread],
    inflight: inflightItems,
    inflightSections,
    inflightSummary,
    inbox: inboxItems,
    ids: {
      projectId,
      areaCoreId,
      areaUiId,
      lateMsId,
      blockedTaskId,
      prTaskId,
      runTaskId,
      unassignedTaskId,
      uiRunTaskId,
      cancelledTaskId,
      silentHostId,
      onlineHostId,
      decisionThreadId,
      invitedPersonId,
    },
    titles: {
      blockedTask: blockedTask.title,
      runningTask: runningTask.title,
      prTask: prTask.title,
      silentDevice: silentDevice.display_name,
      areaCore: areaCore.name,
      milestone: milestone.title,
      project: project.name,
    },
    reasons: {
      blockedTask: blockedTask.block_reason,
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
          active_tasks: 5,
          blocked_tasks: 1,
          open_prs: 1,
          needs_human: 1,
          drift_count: fixture.areas.filter((a) => Number(a.drift_count || 0) > 0).length,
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
      sendJson(res, { days: [], completed_total: 0, created_total: 5, series: [] });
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
        summary: fixture.inflightSummary,
        sections: fixture.inflightSections,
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
      const proj = u.searchParams.get('project_id');
      const ms = u.searchParams.get('milestone_id');
      const filtered = fixture.tasks.filter((t) => {
        if (proj && t.project_id !== proj) return false;
        if (ms && t.milestone_id !== ms) return false;
        return true;
      });
      sendJson(res, { tasks: filtered, items: filtered });
      return;
    }
    if (p.startsWith('/api/tasks/') && p.endsWith('/audit')) {
      sendJson(res, { events: [], items: [], audit: [] });
      return;
    }
    if (p.startsWith('/api/tasks/') && p.endsWith('/timeline')) {
      sendJson(res, { events: [], items: [], timeline: [] });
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
const AUDIT_VIEW_FN = `function auditCurrentView(viewName, viewportName) {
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

  function hasInteractiveAncestor(el) {
    let cur = el.parentElement;
    while (cur && cur.nodeType === 1) {
      const tag = cur.tagName;
      if (tag === 'BUTTON') return true;
      if (tag === 'A' && cur.hasAttribute('href')) return true;
      if (cur.hasAttribute('data-ref') && String(cur.getAttribute('data-ref') || '').trim().length > 0) return true;
      if (cur.hasAttribute('data-list') && String(cur.getAttribute('data-list') || '').trim().length > 0) return true;
      if (cur.hasAttribute('data-hm-kpi') && String(cur.getAttribute('data-hm-kpi') || '').trim().length > 0) return true;
      if (cur.hasAttribute('onclick')) return true;
      const role = String(cur.getAttribute('role') || '').toLowerCase();
      if (role === 'button' || role === 'link') return true;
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
          viewport: viewportName,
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
        viewport: viewportName,
        view: viewName,
        role,
        tag: el.tagName.toLowerCase(),
        cls: String(el.getAttribute('class') || '').slice(0, 80),
        text: txt.slice(0, 100),
      });
    }
  }

  // 3. Check ③: Any visible data-noref="parent-hit" MUST have a genuinely interactive ancestor
  const parentHitOffenders = [];
  for (const root of roots) {
    if (!isVisible(root)) continue;
    for (const el of root.querySelectorAll('[data-noref="parent-hit"]')) {
      if (!isVisible(el)) continue;
      if (hasInteractiveAncestor(el)) continue;
      const p = el.parentElement;
      parentHitOffenders.push({
        viewport: viewportName,
        view: viewName,
        tag: el.tagName.toLowerCase(),
        cls: String(el.getAttribute('class') || '').slice(0, 80),
        text: (el.innerText || el.textContent || '').replace(/\\s+/g, ' ').trim().slice(0, 80),
        parentTag: p ? p.tagName.toLowerCase() : '',
        parentCls: p ? String(p.getAttribute('class') || '').slice(0, 80) : '',
      });
    }
  }

  // 7. Check ⑦: Typography hierarchy on Home & Decisions-inbox
  const typographyFailures = [];
  if (viewName === 'home' || viewName === 'decisions-inbox') {
    const parseFontWeight = (cs) => {
      const w = String(cs.fontWeight || '').trim().toLowerCase();
      if (w === 'bold') return 700;
      if (w === 'normal') return 400;
      const n = parseFloat(w);
      return Number.isFinite(n) ? n : 400;
    };
    const rows = document.querySelectorAll('#mainView .hm-inbox-row, #mainView .hm-ms-row, #mainView .hm-person-row');
    for (const row of rows) {
      if (!isVisible(row)) continue;
      const rawTitles = Array.from(row.querySelectorAll('.hm-inbox-title, .hm-ms-title, .hm-person-name')).filter(isVisible);
      const titleEls = rawTitles.map((el) => {
        const btn = el.querySelector('.pt-ref-title, button');
        return (btn && isVisible(btn)) ? btn : el;
      });
      if (titleEls.length === 0) {
        for (const el of row.querySelectorAll('.pt-ref-title')) {
          if (isVisible(el)) titleEls.push(el);
        }
      }
      const seenReasons = new Set();
      const reasonEls = [];
      for (const el of row.querySelectorAll('.hm-inbox-reason, .pt-ref-block')) {
        if (!isVisible(el)) continue;
        const inner = el.matches('.hm-inbox-reason') ? el.querySelector('.pt-ref-block') : null;
        const target = (inner && isVisible(inner)) ? inner : el;
        if (seenReasons.has(target)) continue;
        seenReasons.add(target);
        reasonEls.push(target);
      }
      for (const tEl of titleEls) {
        const tCs = getComputedStyle(tEl);
        const tWeight = parseFontWeight(tCs);
        const tColor = tCs.color;
        const tText = (tEl.innerText || tEl.textContent || '').replace(/\\s+/g, ' ').trim().slice(0, 80);
        if (tWeight < 600) {
          typographyFailures.push({
            viewport: viewportName,
            view: viewName,
            check: 'title-weight',
            cls: String(tEl.getAttribute('class') || '').slice(0, 80),
            fontWeight: tWeight,
            color: tColor,
            text: tText,
          });
        }
        for (const rEl of reasonEls) {
          const rCs = getComputedStyle(rEl);
          if (tColor === rCs.color) {
            typographyFailures.push({
              viewport: viewportName,
              view: viewName,
              check: 'title-reason-same-color',
              titleCls: String(tEl.getAttribute('class') || '').slice(0, 60),
              reasonCls: String(rEl.getAttribute('class') || '').slice(0, 60),
              color: tColor,
              titleText: tText,
              reasonText: (rEl.innerText || rEl.textContent || '').replace(/\\s+/g, ' ').trim().slice(0, 80),
            });
          }
        }
      }
      for (const rEl of reasonEls) {
        const rCs = getComputedStyle(rEl);
        const rWeight = parseFontWeight(rCs);
        if (rWeight > 500) {
          typographyFailures.push({
            viewport: viewportName,
            view: viewName,
            check: 'reason-weight',
            cls: String(rEl.getAttribute('class') || '').slice(0, 80),
            fontWeight: rWeight,
            color: rCs.color,
            text: (rEl.innerText || rEl.textContent || '').replace(/\\s+/g, ' ').trim().slice(0, 80),
          });
        }
      }
    }
  }

  return { view: viewName, rawIdOffenders, refOffenders, parentHitOffenders, typographyFailures };
}`;

const AUDIT_BUTTONS_FN = `function auditUnstyledButtons(viewName, viewportName, themeName) {
  function isVisible(el) {
    if (!el || el.nodeType !== 1) return false;
    if (el.hidden || el.getAttribute('aria-hidden') === 'true') return false;
    const cs = getComputedStyle(el);
    if (cs.display === 'none' || cs.visibility === 'hidden' || parseFloat(cs.opacity) === 0) return false;
    if (el.classList && el.classList.contains('sr-only')) return false;
    const r = el.getBoundingClientRect();
    return r.width > 0 && r.height > 0;
  }

  const failures = [];
  for (const btn of document.querySelectorAll('button')) {
    if (!isVisible(btn)) continue;
    const cs = getComputedStyle(btn);
    const bg = cs.backgroundColor;
    const borderTopColor = cs.borderTopColor;
    const borderStyle = cs.borderStyle;
    const borderTopStyle = cs.borderTopStyle;
    const appearance = cs.appearance || cs.webkitAppearance || '';
    const isDefaultBg = bg === 'rgb(239, 239, 239)';
    const isOutsetGrayBorder = borderTopColor === 'rgb(118, 118, 118)' && (borderStyle === 'outset' || borderTopStyle === 'outset');
    const isUnstyledAppearance = appearance === 'button' && (
      bg === 'rgb(239, 239, 239)' ||
      borderStyle === 'outset' ||
      borderTopStyle === 'outset' ||
      borderTopColor === 'rgb(118, 118, 118)' ||
      (bg === 'rgba(0, 0, 0, 0)' && borderTopStyle === 'outset')
    );
    if (!isDefaultBg && !isOutsetGrayBorder && !isUnstyledAppearance) continue;
    const reasons = [];
    if (isDefaultBg) reasons.push('default-buttonface-bg');
    if (isOutsetGrayBorder) reasons.push('outset-gray-border');
    if (isUnstyledAppearance) reasons.push('unstyled-appearance-button');
    failures.push({
      viewport: viewportName,
      theme: themeName,
      view: viewName,
      reasons,
      id: btn.id || '',
      cls: String(btn.getAttribute('class') || '').slice(0, 80),
      text: (btn.innerText || btn.textContent || btn.getAttribute('aria-label') || '').replace(/\\s+/g, ' ').trim().slice(0, 80),
      backgroundColor: bg,
      borderTopColor,
      borderStyle,
      borderTopStyle,
      appearance,
    });
  }
  return failures;
}`;

const CHECK6_VIEWPORTS = [
  { name: 'laptop-1024x768', width: 1024, height: 768, mobile: false },
  { name: 'desktop-1440x900', width: 1440, height: 900, mobile: false },
  { name: 'wide-1920x1080', width: 1920, height: 1080, mobile: false },
];

const CHECK6_ROOM_VIEWPORTS = [
  { name: 'laptop-1280x800', width: 1280, height: 800, mobile: false },
  { name: 'desktop-1440x900', width: 1440, height: 900, mobile: false },
  { name: 'wide-1920x1080', width: 1920, height: 1080, mobile: false },
];

const VIEWPORTS = [
  { name: 'desktop', width: 1440, height: 900, mobile: false },
  { name: 'mobile', width: 390, height: 844, mobile: true },
];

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
  let currentTargetId = null;

  function attachWs(socket) {
    ws = socket;
    socket.addEventListener('message', (ev) => {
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
  }

  attachWs(ws);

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

  async function replaceWithFreshTab() {
    const res = await fetch(`http://127.0.0.1:${debugPort}/json/new?about:blank`, { method: 'PUT' });
    if (!res.ok) throw new Error(`CDP /json/new failed: ${res.status}`);
    const info = await res.json();
    const prevTargetId = currentTargetId;
    const prevWs = ws;
    pending.clear();
    const nextWs = new WebSocket(info.webSocketDebuggerUrl);
    await new Promise((r, j) => {
      nextWs.addEventListener('open', r, { once: true });
      nextWs.addEventListener('error', j, { once: true });
    });
    attachWs(nextWs);
    currentTargetId = info.id;
    try { prevWs?.close?.(); } catch {}
    if (prevTargetId) {
      try { await fetch(`http://127.0.0.1:${debugPort}/json/close/${prevTargetId}`); } catch {}
    }
    await send('Page.enable');
    await send('Runtime.enable');
  }

  await send('Page.enable');
  await send('Runtime.enable');
  try {
    const listRes = await fetch(`http://127.0.0.1:${debugPort}/json/list`);
    if (listRes.ok) {
      const list = await listRes.json();
      const first = list.find((t) => t.webSocketDebuggerUrl === wsUrl);
      if (first) currentTargetId = first.id;
    }
  } catch {}

  const navFailures = [];
  const decisionFailures = [];
  const allRawIdOffenders = [];
  const allRefOffenders = [];
  const allParentHitOffenders = [];
  const check1Failures = [];
  const check2Failures = [];
  const check4Failures = [];
  const check5Failures = [];
  const check6Failures = [];
  const check7Failures = [];
  const check8Failures = [];
  const viewsAudited = [];
  const navAudits = {};
  const decisionsAudits = {};

  async function loadFresh(vp, hash = '', freshTab = false) {
    if (freshTab) {
      await replaceWithFreshTab();
    }
    await send('Emulation.setDeviceMetricsOverride', {
      width: vp.width,
      height: vp.height,
      deviceScaleFactor: 1,
      mobile: vp.mobile,
    });
    await send('Page.navigate', { url: `${url}${hash}` });
    await sleep(450);
    await evalJs(`(async () => {
      const t0 = Date.now();
      while (Date.now() - t0 < 5000) {
        const main = document.getElementById('mainView');
        if (main && (main.innerText || '').trim().length > 10) break;
        await new Promise((r) => setTimeout(r, 100));
      }
    })()`);
    await sleep(250);
  }

  async function clickTab(tab, vp) {
    const ok = await evalJs(`(() => {
      const sel = ${JSON.stringify(vp.mobile)}
        ? ['.mob-nav-btn[data-mob-tab="${tab}"]', '.folder-tab[data-tab="${tab}"]', '[data-tab="${tab}"]']
        : ['.folder-tab[data-tab="${tab}"]', '.mob-nav-btn[data-mob-tab="${tab}"]', '[data-tab="${tab}"]'];
      for (const s of sel) {
        const btn = document.querySelector(s);
        if (btn) { btn.click(); return true; }
      }
      return false;
    })()`);
    await sleep(350);
    return ok;
  }

  async function getInspState(vp) {
    return evalJs(`(() => {
      const isMob = ${JSON.stringify(vp.mobile)};
      const root = document.getElementById('appRoot');
      const insp = document.getElementById('rightInspector');
      const titleEl = document.getElementById('inspTitle');
      const eyeEl = document.getElementById('inspEyebrow');
      const mainEl = document.getElementById('mainView');
      const cs = insp ? getComputedStyle(insp) : null;
      const r = insp ? insp.getBoundingClientRect() : null;
      const visible = Boolean(insp && cs && cs.display !== 'none' && cs.visibility !== 'hidden' && r && r.width > 0 && r.height > 0);
      const open = isMob
        ? Boolean(insp && insp.classList.contains('mob-open') && visible)
        : Boolean(root && !root.classList.contains('insp-closed') && visible);
      return {
        open,
        eyebrow: (eyeEl?.textContent || '').trim(),
        title: (titleEl?.textContent || '').trim(),
        view: mainEl?.getAttribute('data-view') || '',
        hash: location.hash || '',
        historyLen: history.length,
        tasksCount: document.querySelectorAll('#mainView .task-card[data-task-id], #mainView tr[data-task-id]').length,
      };
    })()`);
  }

  async function goBack() {
    await evalJs(`history.back()`);
    await sleep(450);
  }

  async function getTaskListSnapshot() {
    return evalJs(`(() => {
      const mainEl = document.getElementById('mainView');
      const ids = [];
      const seen = new Set();
      const nodes = document.querySelectorAll('#mainView .task-card[data-task-id], #mainView .tasks-tbl-desktop tr[data-task-id]');
      for (const el of nodes) {
        const id = el.getAttribute('data-task-id');
        if (!id || seen.has(id)) continue;
        seen.add(id);
        ids.push(id);
      }
      return {
        view: mainEl?.getAttribute('data-view') || '',
        hash: location.hash || '',
        taskIds: ids,
        count: ids.length,
        text: (mainEl?.innerText || '').replace(/\\s+/g, ' ').trim().slice(0, 140),
      };
    })()`);
  }

  for (const vp of VIEWPORTS) {
    const vpTag = `${vp.name}(${vp.width}x${vp.height})`;
    if (verbose) console.log(`\n=== Viewport: ${vpTag} ===`);

    // --- Static / DOM rule audits across all views ---
    await loadFresh(vp);

    const navAudit = await evalJs(`(() => {
      const topTabs = Array.from(document.querySelectorAll('#folderTabs .folder-tab')).map((el) => {
        const clone = el.cloneNode(true);
        clone.querySelectorAll('.ft-badge, .ft-num, .sr-only').forEach((n) => n.remove());
        return (clone.textContent || '').replace(/\\s+/g, ' ').trim();
      });
      const mobTabs = Array.from(document.querySelectorAll('.mob-bottom-nav .mob-nav-btn[data-mob-tab]')).map((el) => {
        const clone = el.cloneNode(true);
        clone.querySelectorAll('.mob-nav-badge, .mob-badge, .sr-only').forEach((n) => n.remove());
        return (clone.textContent || '').replace(/\\s+/g, ' ').trim();
      });
      return {
        tabs: topTabs,
        mobTabs,
        hasIconRail: Boolean(document.getElementById('iconRail')),
        hasOpsToolsMenu: Boolean(document.getElementById('opsToolsMenu')),
        mobMoreTabCount: document.querySelectorAll('[data-mob-more-tab]').length,
      };
    })()`);
    navAudits[vp.name] = navAudit;

    const expectedTabs = ['홈', '목표·일정', '할일', '결정', '팀'];
    if (JSON.stringify(navAudit.tabs) !== JSON.stringify(expectedTabs)) {
      navFailures.push(`[${vpTag}] Expected 5-tab top bar ${JSON.stringify(expectedTabs)}, got ${JSON.stringify(navAudit.tabs)}`);
    }
    if (vp.mobile && navAudit.mobTabs.length > 0 && JSON.stringify(navAudit.mobTabs) !== JSON.stringify(expectedTabs)) {
      navFailures.push(`[${vpTag}] Expected 5-tab mobile bottom nav ${JSON.stringify(expectedTabs)}, got ${JSON.stringify(navAudit.mobTabs)}`);
    }
    if (navAudit.hasIconRail) navFailures.push(`[${vpTag}] Removed #iconRail is still present`);
    if (navAudit.hasOpsToolsMenu) navFailures.push(`[${vpTag}] Removed #opsToolsMenu is still present`);

    async function audit(name) {
      const res = await evalJs(`(${AUDIT_VIEW_FN})(${JSON.stringify(name)}, ${JSON.stringify(vp.name)})`);
      viewsAudited.push(`${vp.name}:${name}`);
      allRawIdOffenders.push(...res.rawIdOffenders);
      allRefOffenders.push(...res.refOffenders);
      allParentHitOffenders.push(...res.parentHitOffenders);
      check7Failures.push(...(res.typographyFailures || []));

      let btnLight = [];
      let btnDark = [];
      const prevTheme = await evalJs(`document.documentElement.getAttribute('data-theme')`);
      try {
        await evalJs(`document.documentElement.setAttribute('data-theme', 'light')`);
        btnLight = await evalJs(`(${AUDIT_BUTTONS_FN})(${JSON.stringify(name)}, ${JSON.stringify(vp.name)}, 'light')`);
        await evalJs(`document.documentElement.setAttribute('data-theme', 'dark')`);
        btnDark = await evalJs(`(${AUDIT_BUTTONS_FN})(${JSON.stringify(name)}, ${JSON.stringify(vp.name)}, 'dark')`);
      } finally {
        await evalJs(
          prevTheme === null
            ? `document.documentElement.removeAttribute('data-theme')`
            : `document.documentElement.setAttribute('data-theme', ${JSON.stringify(prevTheme)})`
        );
      }
      check8Failures.push(...btnLight, ...btnDark);

      if (verbose) {
        console.log(
          `  [view] ${name}: rawIds=${res.rawIdOffenders.length} missingRef=${res.refOffenders.length} badParentHit=${res.parentHitOffenders.length} typo=${(res.typographyFailures || []).length} unstyledBtn=${btnLight.length}/${btnDark.length}`
        );
      }
    }

    // 1. Home + project inspector
    await clickTab('portfolio', vp);
    await audit('home');
    const pfClicked = await evalJs(`(() => {
      const card = document.querySelector('#mainView .pf-card .pf-title') || document.querySelector('#mainView .pf-card');
      if (!card) return false;
      card.click();
      return true;
    })()`);
    await sleep(300);
    if (pfClicked) await audit('home+project-inspector');

    // 2. WBS (late milestone + inspector)
    await clickTab('wbs', vp);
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
    await clickTab('tasks', vp);
    await audit('tasks');
    const taskClicked = await evalJs(`(() => {
      const card = document.querySelector('#mainView .task-card[data-task-id="T-01"]') || document.querySelector('#mainView .task-card');
      if (!card) return false;
      card.click();
      return true;
    })()`);
    await sleep(250);
    if (taskClicked) await audit('tasks+blocked-task-inspector');

    // 4. Areas all-view
    await clickTab('portfolio', vp);
    const areaOpened = await evalJs(`(async () => {
      const card = document.querySelector('#mainView .pf-card .pf-title') || document.querySelector('#mainView .pf-card');
      if (card) card.click();
      await new Promise((r) => setTimeout(r, 220));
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
      await evalJs(`document.querySelector('#mainView .area-card[data-area-card], #mainView .area-card, #mainView [data-area-id]')?.click()`);
      await sleep(220);
      await audit('areas+inspector');
    }

    // 5. PR all-view
    await clickTab('portfolio', vp);
    const prOpened = await evalJs(`(async () => {
      const card = document.querySelector('#mainView .pf-card .pf-title') || document.querySelector('#mainView .pf-card');
      if (card) card.click();
      await new Promise((r) => setTimeout(r, 220));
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
      await evalJs(`document.querySelector('#mainView .inf-item[data-inf-item], #mainView .inf-item, #mainView [data-pr-number]')?.click()`);
      await sleep(220);
      await audit('pr+inspector');
    }

    // 6. Decisions (2-view check: 확인할 일 / 대화)
    await clickTab('threads', vp);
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
    decisionsAudits[vp.name] = decisionsAudit;
    if (
      JSON.stringify(decisionsAudit.labels) !== JSON.stringify(['확인할 일', '대화']) ||
      decisionsAudit.legacyModes.length > 0
    ) {
      decisionFailures.push(
        `[${vpTag}] Expected Decisions 2-view ["확인할 일","대화"] with no legacy modes, got labels=${JSON.stringify(decisionsAudit.labels)} modes=${JSON.stringify(decisionsAudit.modes)} legacy=${JSON.stringify(decisionsAudit.legacyModes)}`
      );
    }
    await audit('decisions-inbox');
    await evalJs(`document.querySelector('#threadModeSwitch button[data-thmode="room"]')?.click()`);
    await sleep(300);
    await evalJs(`document.querySelector('#mainView .ch-btn[data-room-thread]')?.click()`);
    await sleep(280);
    await audit('decisions-room');

    // 7. Team (silent device + invited person)
    await clickTab('devices', vp);
    await audit('team');
    await evalJs(`(() => {
      const dev = document.querySelector('#mainView [data-ref="device:mcp-silent-01"]')
        || document.querySelector('#mainView [data-host-id="mcp-silent-01"]')
        || document.querySelector('#mainView [data-mob-dev-card="mcp-silent-01"]');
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

    // --- Check ①: Back-navigation & inspector close (catches Item 1) ---
    // Each case runs in an isolated fresh browser tab (history.length starts clean).
    // ①-a: 할일 -> task 1 -> task 2 -> history.back() (task 1 open) -> history.back() (CLOSED, 할일 list visible)
    await loadFresh(vp, '#tab=tasks', true);
    const sBeforeT1 = await getInspState(vp);
    const t1Clicked = await evalJs(`(() => {
      const card = document.querySelector('#mainView .task-card[data-task-id="${fixture.ids.blockedTaskId}"]');
      if (!card) return false;
      card.click();
      return true;
    })()`);
    await sleep(300);
    const sAfterT1 = await getInspState(vp);
    if (!t1Clicked || !sAfterT1.open || !sAfterT1.title.includes(fixture.titles.blockedTask)) {
      check1Failures.push({
        viewport: vp.name,
        check: 'task1-open',
        reason: `Expected task 1 (${fixture.titles.blockedTask}) inspector open, got clicked=${t1Clicked} state=${JSON.stringify(sAfterT1)}`,
      });
    } else {
      const t2Clicked = await evalJs(`(() => {
        const card = document.querySelector('#mainView .task-card[data-task-id="${fixture.ids.runTaskId}"]');
        if (!card) return false;
        card.click();
        return true;
      })()`);
      await sleep(300);
      const sAfterT2 = await getInspState(vp);
      if (!t2Clicked || !sAfterT2.open || !sAfterT2.title.includes(fixture.titles.runningTask)) {
        check1Failures.push({
          viewport: vp.name,
          check: 'task2-open',
          reason: `Expected task 2 (${fixture.titles.runningTask}) inspector open, got clicked=${t2Clicked} state=${JSON.stringify(sAfterT2)}`,
        });
      } else if (sAfterT2.historyLen < sBeforeT1.historyLen + 2) {
        check1Failures.push({
          viewport: vp.name,
          check: 'task1->task2-history-push',
          reason: `Clicking task 1 then task 2 did not push 2 history entries (before=${sBeforeT1.historyLen}, afterT1=${sAfterT1.historyLen}, afterT2=${sAfterT2.historyLen}, hash=${sAfterT2.hash})`,
        });
      } else {
        await goBack();
        const sBack1 = await getInspState(vp);
        if (!sBack1.open || !sBack1.title.includes(fixture.titles.blockedTask)) {
          check1Failures.push({
            viewport: vp.name,
            check: 'task2->back->task1',
            reason: `After 1st history.back(), expected task 1 (${fixture.titles.blockedTask}) inspector open, got ${JSON.stringify(sBack1)}`,
          });
        }
        await goBack();
        const sBack2 = await getInspState(vp);
        if (sBack2.open || sBack2.view !== 'tasks' || sBack2.tasksCount === 0) {
          check1Failures.push({
            viewport: vp.name,
            check: 'task1->back->closed',
            reason: `After 2nd history.back(), expected inspector CLOSED and 할일 list visible, got ${JSON.stringify(sBack2)}`,
          });
        }
      }
    }

    // ①-b..f: single click -> history.back() -> CLOSED for PR, 컴퓨터, 영역, 목표, Home 프로젝트
    const singleBackCases = [
      {
        name: 'pr-row->back->closed',
        hash: '#tab=inflight',
        clickExpr: `(() => {
          const row = document.querySelector('#mainView .inf-item[data-inf-item]')
            || document.querySelector('#mainView [data-pr-number]');
          if (!row) return false;
          row.click();
          return true;
        })()`,
      },
      {
        name: 'computer->back->closed',
        hash: '#tab=devices',
        clickExpr: `(() => {
          const dev = document.querySelector('#mainView [data-ref="device:${fixture.ids.silentHostId}"]')
            || document.querySelector('#mainView [data-host-id="${fixture.ids.silentHostId}"]')
            || document.querySelector('#mainView [data-mob-dev-card="${fixture.ids.silentHostId}"]');
          if (!dev) return false;
          dev.click();
          return true;
        })()`,
      },
      {
        name: 'area->back->closed',
        hash: '#tab=areas',
        clickExpr: `(() => {
          const card = document.querySelector('#mainView .area-card[data-area-card="${fixture.ids.areaCoreId}"]')
            || document.querySelector('#mainView .area-card[data-area-card]');
          if (!card) return false;
          card.click();
          return true;
        })()`,
      },
      {
        name: 'milestone->back->closed',
        hash: '#tab=wbs',
        clickExpr: `(() => {
          const row = document.querySelector('#mainView .wbs-ms-row[data-id="${fixture.ids.lateMsId}"]')
            || document.querySelector('#mainView .wbs-ms-row, #mainView [data-wbs-row="ms"]');
          if (!row) return false;
          row.click();
          return true;
        })()`,
      },
      {
        name: 'home-project-card->back->closed',
        hash: '#tab=portfolio',
        clickExpr: `(() => {
          const card = document.querySelector('#mainView .pf-card .pf-title')
            || document.querySelector('#mainView .pf-card');
          if (!card) return false;
          card.click();
          return true;
        })()`,
      },
    ];

    for (const c of singleBackCases) {
      await loadFresh(vp, c.hash, true);
      const sBefore = await getInspState(vp);
      const clicked = await evalJs(c.clickExpr);
      await sleep(320);
      const sOpen = await getInspState(vp);
      if (!clicked || !sOpen.open) {
        check1Failures.push({
          viewport: vp.name,
          check: c.name,
          reason: `Could not open inspector before back() (clicked=${clicked}, state=${JSON.stringify(sOpen)})`,
        });
        continue;
      }
      if (sOpen.historyLen <= sBefore.historyLen) {
        check1Failures.push({
          viewport: vp.name,
          check: c.name,
          reason: `Opening inspector did not push a history entry (before=${sBefore.historyLen}, after=${sOpen.historyLen}, hash=${sOpen.hash})`,
        });
        continue;
      }
      await goBack();
      const sClosed = await getInspState(vp);
      if (sClosed.open) {
        check1Failures.push({
          viewport: vp.name,
          check: c.name,
          reason: `After history.back(), inspector remained OPEN (${JSON.stringify(sClosed)})`,
        });
      }
    }

    // --- Check ②: count == opened list count & filter integrity (catches Item 3) ---
    // ②-a: Home "맡은 쪽 없는 할일 N개" click -> count == N, hash includes unassigned filter, no cancelled task
    await loadFresh(vp, '#tab=portfolio');
    const unassignedInfo = await evalJs(`(() => {
      const btn = document.querySelector('#mainView .hm-unassigned-strip .hm-unassigned-cnt');
      if (!btn) return null;
      const text = (btn.textContent || '').trim();
      const m = text.match(/(\\d+)/);
      const n = m ? Number(m[1]) : NaN;
      btn.click();
      return { text, n, tag: btn.tagName.toLowerCase(), disabled: Boolean(btn.disabled) };
    })()`);
    await sleep(400);
    if (!unassignedInfo || !Number.isFinite(unassignedInfo.n) || unassignedInfo.n <= 0) {
      check2Failures.push({
        viewport: vp.name,
        check: 'home-unassigned-count',
        reason: `Unassigned count button missing or non-positive: ${JSON.stringify(unassignedInfo)}`,
      });
    } else {
      const snap = await getTaskListSnapshot();
      const hasUnassignedInHash = /__unassigned__|unassigned/i.test(decodeURIComponent(snap.hash));
      if (snap.count !== unassignedInfo.n || !hasUnassignedInHash || snap.taskIds.includes(fixture.ids.cancelledTaskId)) {
        check2Failures.push({
          viewport: vp.name,
          check: 'home-unassigned-count',
          reason: `Expected count=${unassignedInfo.n} with unassigned filter in hash and no ${fixture.ids.cancelledTaskId}; got count=${snap.count} taskIds=${JSON.stringify(snap.taskIds)} hash=${snap.hash}`,
        });
      }
    }

    // ②-b: Project card "N 하는 중" click -> count == N, no cancelled task
    await loadFresh(vp, '#tab=portfolio');
    const doingInfo = await evalJs(`(() => {
      const cells = Array.from(document.querySelectorAll('#mainView .pf-card .mini-4 .mini-cell'));
      const target = cells.find((c) => (c.textContent || '').includes('하는 중'));
      if (!target) return null;
      const b = target.querySelector('b') || target;
      const m = (b.textContent || '').trim().match(/(\\d+)/);
      const n = m ? Number(m[1]) : NaN;
      target.click();
      return { text: (target.textContent || '').replace(/\\s+/g, ' ').trim(), n };
    })()`);
    await sleep(400);
    if (!doingInfo || !Number.isFinite(doingInfo.n) || doingInfo.n <= 0) {
      check2Failures.push({
        viewport: vp.name,
        check: 'project-card-doing-count',
        reason: `Project card "하는 중" metric cell missing or non-positive: ${JSON.stringify(doingInfo)}`,
      });
    } else {
      const snap = await getTaskListSnapshot();
      if (snap.count !== doingInfo.n || snap.taskIds.includes(fixture.ids.cancelledTaskId)) {
        check2Failures.push({
          viewport: vp.name,
          check: 'project-card-doing-count',
          reason: `Expected count=${doingInfo.n} and no ${fixture.ids.cancelledTaskId}; got count=${snap.count} taskIds=${JSON.stringify(snap.taskIds)} hash=${snap.hash}`,
        });
      }
    }

    // ②-c: Computer inspector "할일 보드 ↗" click -> filtered to mcp-silent-01 (NOT full unfiltered list, NO cancelled task)
    await loadFresh(vp, '#tab=devices');
    const devJump = await evalJs(`(async () => {
      const dev = document.querySelector('#mainView [data-ref="device:${fixture.ids.silentHostId}"]')
        || document.querySelector('#mainView [data-host-id="${fixture.ids.silentHostId}"]')
        || document.querySelector('#mainView [data-mob-dev-card="${fixture.ids.silentHostId}"]');
      if (!dev) return { ok: false, step: 'find-device' };
      dev.click();
      await new Promise((r) => setTimeout(r, 250));
      const chip = Array.from(document.querySelectorAll('#rightInspector button.mob-insp-jump-chip, #rightInspector button'))
        .find((b) => (b.textContent || '').includes('할일 보드'));
      if (!chip) return { ok: false, step: 'find-chip' };
      chip.click();
      return { ok: true };
    })()`);
    await sleep(450);
    if (!devJump || !devJump.ok) {
      check2Failures.push({
        viewport: vp.name,
        check: 'computer-inspector-task-filter',
        reason: `Could not click computer inspector "할일 보드 ↗": ${JSON.stringify(devJump)}`,
      });
    } else {
      const snap = await getTaskListSnapshot();
      const nonSilentIds = [fixture.ids.prTaskId, fixture.ids.runTaskId, fixture.ids.unassignedTaskId, fixture.ids.uiRunTaskId];
      const leakedOther = nonSilentIds.filter((id) => snap.taskIds.includes(id));
      const leakedCancelled = snap.taskIds.includes(fixture.ids.cancelledTaskId);
      if (snap.view !== 'tasks' || !snap.taskIds.includes(fixture.ids.blockedTaskId) || leakedOther.length > 0 || leakedCancelled) {
        check2Failures.push({
          viewport: vp.name,
          check: 'computer-inspector-task-filter',
          reason: `Expected only ${fixture.ids.silentHostId} active task (${fixture.ids.blockedTaskId}), leakedOther=${JSON.stringify(leakedOther)} leakedCancelled=${leakedCancelled} taskIds=${JSON.stringify(snap.taskIds)} hash=${snap.hash}`,
        });
      }
    }

    // ②-d: Area inspector "할일 보드 ↗" click -> filtered to area-core (excludes area-ui T-05 & cancelled T-06)
    await loadFresh(vp, '#tab=areas');
    const areaJump = await evalJs(`(async () => {
      const card = document.querySelector('#mainView .area-card[data-area-card="${fixture.ids.areaCoreId}"]')
        || document.querySelector('#mainView .area-card[data-area-card]');
      if (!card) return { ok: false, step: 'find-area' };
      card.click();
      await new Promise((r) => setTimeout(r, 250));
      const chip = Array.from(document.querySelectorAll('#rightInspector button.mob-insp-jump-chip, #rightInspector button'))
        .find((b) => (b.textContent || '').includes('할일 보드'));
      if (!chip) return { ok: false, step: 'find-chip' };
      chip.click();
      return { ok: true };
    })()`);
    await sleep(450);
    if (!areaJump || !areaJump.ok) {
      check2Failures.push({
        viewport: vp.name,
        check: 'area-inspector-task-filter',
        reason: `Could not click area inspector "할일 보드 ↗": ${JSON.stringify(areaJump)}`,
      });
    } else {
      const snap = await getTaskListSnapshot();
      const leakedOtherArea = snap.taskIds.includes(fixture.ids.uiRunTaskId);
      const leakedCancelled = snap.taskIds.includes(fixture.ids.cancelledTaskId);
      if (snap.view !== 'tasks' || leakedOtherArea || leakedCancelled || snap.count === 0) {
        check2Failures.push({
          viewport: vp.name,
          check: 'area-inspector-task-filter',
          reason: `Expected filtered ${fixture.ids.areaCoreId} tasks (no ${fixture.ids.uiRunTaskId}, no ${fixture.ids.cancelledTaskId}); got count=${snap.count} leakedOtherArea=${leakedOtherArea} leakedCancelled=${leakedCancelled} taskIds=${JSON.stringify(snap.taskIds)} hash=${snap.hash}`,
        });
      }
    }

    if (verbose) {
      console.log(`  [check1] back-nav failures=${check1Failures.filter((f) => f.viewport === vp.name).length}`);
      console.log(`  [check2] count/filter failures=${check2Failures.filter((f) => f.viewport === vp.name).length}`);
    }

    // --- Check ④: "막힌 까닭이 상세에 나오는지" (듀엣2 item 다) ---
    await loadFresh(vp, '#tab=portfolio');
    const homeBlockReasonCheck = await evalJs(`(() => {
      const main = document.getElementById('mainView');
      const txt = (main?.innerText || '').replace(/\\s+/g, ' ').trim();
      return { hasReason: txt.includes(${JSON.stringify(fixture.reasons.blockedTask)}) };
    })()`);
    await loadFresh(vp, '#tab=tasks');
    const t01InspCheck = await evalJs(`(async () => {
      const card = document.querySelector('#mainView .task-card[data-task-id="${fixture.ids.blockedTaskId}"]');
      if (!card) return { clicked: false, inspOpen: false, hasReason: false, hasFallback: false, text: '' };
      card.click();
      await new Promise((r) => setTimeout(r, 320));
      const isMob = ${JSON.stringify(vp.mobile)};
      const root = document.getElementById('appRoot');
      const insp = document.getElementById('rightInspector');
      const cs = insp ? getComputedStyle(insp) : null;
      const r = insp ? insp.getBoundingClientRect() : null;
      const visible = Boolean(insp && cs && cs.display !== 'none' && cs.visibility !== 'hidden' && r && r.width > 0 && r.height > 0);
      const inspOpen = isMob
        ? Boolean(insp && insp.classList.contains('mob-open') && visible)
        : Boolean(root && !root.classList.contains('insp-closed') && visible);
      const text = (insp?.innerText || '').replace(/\\s+/g, ' ').trim();
      const target = ${JSON.stringify(fixture.reasons.blockedTask)};
      return {
        clicked: true,
        inspOpen,
        hasReason: text.includes(target),
        hasFallback: text.includes('막힘 사유가 아직 기록되지 않았습니다'),
        text: text.slice(0, 260),
      };
    })()`);
    if (!homeBlockReasonCheck?.hasReason || !t01InspCheck?.clicked || !t01InspCheck?.inspOpen || !t01InspCheck?.hasReason) {
      check4Failures.push({
        viewport: vp.name,
        check: 'blocked-reason-in-inspector',
        reason: `Expected "${fixture.reasons.blockedTask}" on both Home and ${fixture.ids.blockedTaskId} inspector; got homeHasReason=${Boolean(homeBlockReasonCheck?.hasReason)} clicked=${Boolean(t01InspCheck?.clicked)} inspOpen=${Boolean(t01InspCheck?.inspOpen)} inspHasReason=${Boolean(t01InspCheck?.hasReason)} hasFallback=${Boolean(t01InspCheck?.hasFallback)} inspText=${JSON.stringify(t01InspCheck?.text || '')}`,
      });
    }

    // --- Check ⑤: "커밋 늦음 숫자와 목록" (듀엣2 item 다) ---
    const expectedDriftCount = fixture.areas.filter((a) => Number(a.drift_count || 0) > 0).length;
    await loadFresh(vp, '#tab=portfolio');
    const driftChipInfo = await evalJs(`(async () => {
      const card = document.querySelector('#mainView .pf-card .pf-title') || document.querySelector('#mainView .pf-card');
      if (!card) return { found: false, step: 'open-project-inspector' };
      card.click();
      await new Promise((r) => setTimeout(r, 320));
      const isInteractiveEl = (el) => el.tagName === 'BUTTON'
        || (el.tagName === 'A' && el.hasAttribute('href'))
        || el.hasAttribute('data-list')
        || el.hasAttribute('data-filter')
        || el.hasAttribute('onclick')
        || String(el.getAttribute('role') || '').toLowerCase() === 'button';
      const matching = Array.from(document.querySelectorAll('#rightInspector button, #rightInspector a[href], #rightInspector [data-list="area"], #rightInspector [role="button"], #rightInspector .mini-cell'))
        .filter((el) => /커밋\\s*(늦음|지연)/.test((el.textContent || '').replace(/\\s+/g, ' ').trim()));
      const chip = matching.find(isInteractiveEl) || matching[0];
      if (!chip) return { found: false, step: 'find-drift-chip' };
      const text = (chip.textContent || '').replace(/\\s+/g, ' ').trim();
      const numNode = chip.querySelector('b') || chip;
      const m = (numNode.textContent || text).match(/(\\d+)/);
      const n = m ? Number(m[1]) : NaN;
      const interactive = isInteractiveEl(chip);
      chip.click();
      return { found: true, tag: chip.tagName.toLowerCase(), text, n, interactive };
    })()`);
    await sleep(420);
    if (!driftChipInfo?.found || !Number.isFinite(driftChipInfo.n) || driftChipInfo.n !== expectedDriftCount || !driftChipInfo.interactive) {
      check5Failures.push({
        viewport: vp.name,
        check: 'project-inspector-drift-chip',
        reason: `Expected clickable "커밋 늦음 ${expectedDriftCount}" chip matching drifted area count (${expectedDriftCount}, not behind_main=2); got ${JSON.stringify(driftChipInfo)}`,
      });
    } else {
      const areaSnap = await evalJs(`(() => {
        const main = document.getElementById('mainView');
        const seen = new Set();
        const areaIds = [];
        for (const el of document.querySelectorAll('#mainView .area-card[data-area-card], #mainView tr[data-area-row]')) {
          const id = el.getAttribute('data-area-card') || el.getAttribute('data-area-row') || '';
          if (!id || seen.has(id)) continue;
          seen.add(id);
          areaIds.push(id);
        }
        const mainText = (main?.innerText || '').replace(/\\s+/g, ' ').trim();
        return {
          view: main?.getAttribute('data-view') || '',
          hash: location.hash || '',
          areaIds,
          count: areaIds.length,
          hasEmptyRegistryMsg: mainText.includes('등록된 작업 영역(Area)이 없습니다'),
          textSample: mainText.slice(0, 180),
        };
      })()`);
      if (
        areaSnap.view !== 'areas' ||
        areaSnap.count !== driftChipInfo.n ||
        areaSnap.hasEmptyRegistryMsg ||
        !areaSnap.areaIds.includes(fixture.ids.areaCoreId) ||
        areaSnap.areaIds.includes(fixture.ids.areaUiId)
      ) {
        check5Failures.push({
          viewport: vp.name,
          check: 'drift-chip-area-list-count',
          reason: `Expected Areas view with exactly ${driftChipInfo.n} drifted area (${fixture.ids.areaCoreId}) and never "등록된 작업 영역(Area)이 없습니다"; got ${JSON.stringify(areaSnap)}`,
        });
      }
    }

    // ⑤-b: Empty filtered Areas view must show "조건에 맞는 영역이 없어요" + working clear button
    await loadFresh(vp, '#tab=areas');
    const emptyAreaCheck = await evalJs(`(async () => {
      const approvedBtn = document.querySelector('#mainView [data-area-filter="approved"]');
      if (!approvedBtn) return { ok: false, step: 'find-approved-filter' };
      approvedBtn.click();
      await new Promise((r) => setTimeout(r, 320));
      const main = document.getElementById('mainView');
      const countAreas = () => {
        const seen = new Set();
        for (const el of document.querySelectorAll('#mainView .area-card[data-area-card], #mainView tr[data-area-row]')) {
          const id = el.getAttribute('data-area-card') || el.getAttribute('data-area-row') || '';
          if (id) seen.add(id);
        }
        return seen.size;
      };
      const filteredCount = countAreas();
      const mainText = (main?.innerText || '').replace(/\\s+/g, ' ').trim();
      const hasFilteredEmptyMsg = mainText.includes('조건에 맞는 영역이 없어요');
      const hasWrongEmptyMsg = mainText.includes('등록된 작업 영역(Area)이 없습니다');
      const clearBtn = Array.from(document.querySelectorAll('#mainView .empty-box button, #mainView .empty-coaching-box button, #mainView .empty-state button, #mainView [data-empty-state] button, #mainView [data-area-filter-clear], #mainView [data-area-clear-filters], #mainView button'))
        .find((b) => {
          if (b.classList.contains('pf-pill')) return false;
          if (b.hasAttribute('data-area-filter-clear') || b.hasAttribute('data-area-clear-filters')) return true;
          const t = (b.textContent || '').replace(/\\s+/g, ' ').trim();
          return /(?:필터|조건|거르기)\\s*(?:지우기|해제|초기화|풀기)|지우기|초기화|전체\\s*보기/.test(t);
        });
      let restoredCount = filteredCount;
      let clearLabel = '';
      if (clearBtn) {
        clearLabel = (clearBtn.textContent || '').replace(/\\s+/g, ' ').trim();
        clearBtn.click();
        await new Promise((r) => setTimeout(r, 300));
        restoredCount = countAreas();
      }
      return {
        ok: true,
        filteredCount,
        hasFilteredEmptyMsg,
        hasWrongEmptyMsg,
        hasClearBtn: Boolean(clearBtn),
        clearLabel,
        restoredCount,
        textSample: mainText.slice(0, 200),
      };
    })()`);
    if (
      !emptyAreaCheck?.ok ||
      emptyAreaCheck.filteredCount !== 0 ||
      emptyAreaCheck.hasWrongEmptyMsg ||
      !emptyAreaCheck.hasFilteredEmptyMsg ||
      !emptyAreaCheck.hasClearBtn ||
      emptyAreaCheck.restoredCount !== fixture.areas.length
    ) {
      check5Failures.push({
        viewport: vp.name,
        check: 'area-filtered-empty-state',
        reason: `Expected 0 areas with "조건에 맞는 영역이 없어요" (not "등록된 작업 영역(Area)이 없습니다") and a clear button restoring ${fixture.areas.length} areas; got ${JSON.stringify(emptyAreaCheck)}`,
      });
    }

    if (verbose) {
      console.log(`  [check4] block-reason failures=${check4Failures.filter((f) => f.viewport === vp.name).length}`);
      console.log(`  [check5] drift/empty-area failures=${check5Failures.filter((f) => f.viewport === vp.name).length}`);
    }
  }

  // --- Check ⑥: ".hm-kpi-grid height > 60px & all 4 numbers visible" across 3 desktop viewports ---
  for (const vp of CHECK6_VIEWPORTS) {
    await loadFresh(vp, '#tab=portfolio', true);
    const kpiRes = await evalJs(`(() => {
      const main = document.getElementById('mainView');
      const grid = main ? main.querySelector('.hm-kpi-grid') : null;
      if (!main || !grid) {
        return { found: false, reason: 'missing #mainView or .hm-kpi-grid' };
      }
      const needsOverflow = main.scrollHeight <= main.clientHeight + 200;
      let spacer = null;
      try {
        if (needsOverflow) {
          spacer = document.createElement('div');
          spacer.setAttribute('data-test-overflow-spacer', '1');
          spacer.style.cssText = 'height:1800px;min-height:1800px;flex-shrink:0;pointer-events:none;visibility:hidden;';
          main.appendChild(spacer);
        }
        // Force synchronous layout so flex-shrink triggers if .hm-kpi-grid lacks flex-shrink:0
        void main.offsetHeight;
        const gridRect = grid.getBoundingClientRect();
        const vals = Array.from(grid.querySelectorAll('.kpi-card .k-val'));
        const valStats = vals.map((el, i) => {
          const r = el.getBoundingClientRect();
          return {
            index: i,
            text: (el.innerText || el.textContent || '').replace(/\\s+/g, ' ').trim(),
            height: Math.round(r.height * 100) / 100,
            top: Math.round(r.top * 100) / 100,
            bottom: Math.round(r.bottom * 100) / 100,
            clipped: r.bottom > gridRect.bottom + 2 || r.top < gridRect.top - 2,
          };
        });
        return {
          found: true,
          forcedOverflow: needsOverflow,
          mainScrollHeight: main.scrollHeight,
          mainClientHeight: main.clientHeight,
          gridHeight: Math.round(gridRect.height * 100) / 100,
          gridTop: Math.round(gridRect.top * 100) / 100,
          gridBottom: Math.round(gridRect.bottom * 100) / 100,
          gridFlexShrink: getComputedStyle(grid).flexShrink,
          valCount: vals.length,
          valStats,
        };
      } finally {
        if (spacer && spacer.parentNode) spacer.parentNode.removeChild(spacer);
      }
    })()`);

    if (!kpiRes?.found) {
      check6Failures.push({
        viewport: vp.name,
        check: 'hm-kpi-grid-missing',
        reason: kpiRes?.reason || 'missing .hm-kpi-grid',
      });
    } else {
      const badVals = (kpiRes.valStats || []).filter((v) => v.height <= 10 || v.clipped);
      if (kpiRes.gridHeight <= 60 || kpiRes.valCount !== 4 || badVals.length > 0) {
        check6Failures.push({
          viewport: vp.name,
          check: 'hm-kpi-grid-collapsed-or-clipped',
          gridHeight: kpiRes.gridHeight,
          gridFlexShrink: kpiRes.gridFlexShrink,
          mainScrollHeight: kpiRes.mainScrollHeight,
          mainClientHeight: kpiRes.mainClientHeight,
          forcedOverflow: kpiRes.forcedOverflow,
          valCount: kpiRes.valCount,
          valStats: kpiRes.valStats,
          reason: `Expected .hm-kpi-grid height > 60px and 4 unclipped .k-val elements with height > 10px; got gridHeight=${kpiRes.gridHeight} valCount=${kpiRes.valCount} badVals=${JSON.stringify(badVals)}`,
        });
      }
    }
    if (verbose) {
      console.log(`  [check6] ${vp.name}: failures=${check6Failures.filter((f) => f.viewport === vp.name).length}`);
    }
  }

  // --- Check ⑥-b: ".room-shell composer overflow" at 1280x800, 1440x900, 1920x1080 ---
  // Exclude 1024x768: <=1100px intentionally switches .room-shell to single-column height:auto with outer scroll.
  for (const vp of CHECK6_ROOM_VIEWPORTS) {
    await loadFresh(vp, '#tab=threads', true);
    await evalJs(`document.querySelector('#threadModeSwitch button[data-thmode="room"]')?.click()`);
    await sleep(300);
    await evalJs(`document.querySelector('#mainView .ch-btn[data-room-thread]')?.click()`);
    await sleep(300);
    await evalJs(`(async () => {
      const t0 = Date.now();
      while (Date.now() - t0 < 4000) {
        const shell = document.querySelector('#mainView .room-shell');
        const composer = document.querySelector('#mainView .room-composer-wrap, #mainView .room-composer');
        if (shell && composer) break;
        await new Promise((r) => setTimeout(r, 100));
      }
    })()`);
    const roomRes = await evalJs(`(() => {
      const main = document.getElementById('mainView');
      const shell = main ? main.querySelector('.room-shell') : null;
      const composer = main
        ? (main.querySelector('.room-composer-wrap') || main.querySelector('.room-composer'))
        : null;
      if (!main || !shell || !composer) {
        return {
          found: false,
          scrollHeight: main ? Math.round(main.scrollHeight * 100) / 100 : 0,
          clientHeight: main ? Math.round(main.clientHeight * 100) / 100 : 0,
          composerBottom: 0,
          mainViewBottom: main ? Math.round(main.getBoundingClientRect().bottom * 100) / 100 : 0,
          clippedPx: 0,
          reason: !main
            ? 'missing #mainView'
            : !shell
              ? 'missing .room-shell after switching to room mode'
              : 'missing .room-composer-wrap / .room-composer',
        };
      }
      void main.offsetHeight;
      const mainRect = main.getBoundingClientRect();
      const composerRect = composer.getBoundingClientRect();
      const scrollHeight = Math.round(main.scrollHeight * 100) / 100;
      const clientHeight = Math.round(main.clientHeight * 100) / 100;
      const composerBottom = Math.round(composerRect.bottom * 100) / 100;
      const mainViewBottom = Math.round(mainRect.bottom * 100) / 100;
      const overflowPx = Math.round(Math.max(0, main.scrollHeight - main.clientHeight) * 100) / 100;
      const composerClippedPx = Math.round(Math.max(0, composerRect.bottom - mainRect.bottom) * 100) / 100;
      return {
        found: true,
        scrollHeight,
        clientHeight,
        composerBottom,
        mainViewBottom,
        clippedPx: Math.max(overflowPx, composerClippedPx),
        mainOverflow: main.scrollHeight > main.clientHeight + 1,
        composerClipped: composerRect.bottom > mainRect.bottom + 1,
      };
    })()`);

    if (!roomRes?.found || roomRes.mainOverflow || roomRes.composerClipped) {
      check6Failures.push({
        viewport: vp.name,
        check: 'room-shell-overflow',
        scrollHeight: roomRes?.scrollHeight ?? 0,
        clientHeight: roomRes?.clientHeight ?? 0,
        composerBottom: roomRes?.composerBottom ?? 0,
        mainViewBottom: roomRes?.mainViewBottom ?? 0,
        clippedPx: roomRes?.clippedPx ?? 0,
        reason: !roomRes?.found
          ? (roomRes?.reason || 'missing .room-shell or composer')
          : `Expected mainView.scrollHeight (${roomRes.scrollHeight}) <= clientHeight + 1 (${roomRes.clientHeight + 1}) and composerBottom (${roomRes.composerBottom}) <= mainViewBottom + 1 (${roomRes.mainViewBottom + 1}); clippedPx=${roomRes.clippedPx}`,
      });
    }
    if (verbose) {
      console.log(`  [check6-room] ${vp.name}: failures=${check6Failures.filter((f) => f.viewport === vp.name && f.check === 'room-shell-overflow').length}`);
    }
  }

  const ok =
    pageErrors.length === 0 &&
    navFailures.length === 0 &&
    decisionFailures.length === 0 &&
    allRawIdOffenders.length === 0 &&
    allRefOffenders.length === 0 &&
    allParentHitOffenders.length === 0 &&
    check1Failures.length === 0 &&
    check2Failures.length === 0 &&
    check4Failures.length === 0 &&
    check5Failures.length === 0 &&
    check6Failures.length === 0 &&
    check7Failures.length === 0 &&
    check8Failures.length === 0;

  const report = {
    ok,
    html: htmlPath,
    viewports: VIEWPORTS.map((v) => `${v.name}(${v.width}x${v.height})`),
    check6_viewports: CHECK6_VIEWPORTS.map((v) => v.name),
    check6_room_viewports: CHECK6_ROOM_VIEWPORTS.map((v) => v.name),
    views_audited_count: viewsAudited.length,
    page_errors_count: pageErrors.length,
    page_errors: pageErrors,
    nav_audits: navAudits,
    nav_failures: navFailures,
    decisions_audits: decisionsAudits,
    decision_failures: decisionFailures,
    raw_id_offenders_count: allRawIdOffenders.length,
    raw_id_offenders: allRawIdOffenders,
    ref_offenders_count: allRefOffenders.length,
    ref_offenders: allRefOffenders,
    parent_hit_offenders_count: allParentHitOffenders.length,
    parent_hit_offenders: allParentHitOffenders,
    check1_back_nav_failures_count: check1Failures.length,
    check1_back_nav_failures: check1Failures,
    check2_count_filter_failures_count: check2Failures.length,
    check2_count_filter_failures: check2Failures,
    check4_block_reason_failures_count: check4Failures.length,
    check4_block_reason_failures: check4Failures,
    check5_drift_count_list_failures_count: check5Failures.length,
    check5_drift_count_list_failures: check5Failures,
    check6_kpi_grid_failures_count: check6Failures.length,
    check6_kpi_grid_failures: check6Failures,
    check7_typography_hierarchy_failures_count: check7Failures.length,
    check7_typography_hierarchy_failures: check7Failures,
    check8_unstyled_button_failures_count: check8Failures.length,
    check8_unstyled_button_failures: check8Failures,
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
