(() => {
  'use strict';

  const API_BASE = location.protocol === 'file:' ? 'http://127.0.0.1:8787' : '';

  const TAB_META = {
    portfolio: { label: '홈', num: '0', sub: '지금 상태와 확인할 일, 목표·진척·참여자 현황을 한눈에 봅니다.' },
    wbs: { label: '목표·일정', num: '1', sub: '마일스톤과 과제의 순서·기간을 조정하고 실행 계획을 만듭니다.' },
    tasks: { label: '할일', num: '2', sub: '에이전트에게 맡긴 일의 진행 상태와 작업 이력을 관리합니다.' },
    threads: { label: '결정', num: '3', sub: '결정·합의·질문을 모아 사람의 답변이 필요한 논의를 끝냅니다.' },
    devices: { label: '팀', num: '4', sub: '연결된 장치와 프로젝트 참여자·초대를 관리하고 전송 상태를 확인합니다.' },
    areas: { label: '영역·브랜치', num: '', sub: '브랜치 권한·승인·커밋 흐름을 확인하고 경계 위반을 막습니다.' },
    inflight: { label: 'PR·배포', num: '', sub: '열린 PR과 배포 위험을 검토해 지금 필요한 결정을 내립니다.' }
  };

  const LEGACY_TAB_ALIASES = {
    overview: 'portfolio',
    home: 'portfolio',
    portfolio: 'portfolio',
    goals: 'wbs',
    schedule: 'wbs',
    wbs: 'wbs',
    tasks: 'tasks',
    areas: 'areas',
    inflight: 'inflight',
    threads: 'threads',
    decisions: 'threads',
    inbox: 'threads',
    devices: 'devices',
    people: 'devices',
    team: 'devices'
  };

  function resolveLegacyTab(rawTab) {
    const k = String(rawTab || '').trim().toLowerCase();
    if (!k) return 'portfolio';
    return LEGACY_TAB_ALIASES[k] || (TAB_META[k] ? k : 'portfolio');
  }

  const state = {
    tab: 'portfolio',
    layoutMode: (() => { try { const m = localStorage.getItem('pt.layout.mode'); return ['full', 'rail', 'focus'].includes(m) ? m : 'rail'; } catch { return 'rail'; } })(), // full | rail | focus
    desktopInspOpen: false,
    lastWorkTab: 'wbs',
    inspMode: 'inspector', // inspector | feed
    projectId: '',
    milestoneId: '',
    search: '',
    includeArchived: (() => { try { return localStorage.getItem('pt.includeArchived') === '1'; } catch { return false; } })(),
    // 데이터 캐시
    initialDataLoaded: false,
    initialLoadStartedAt: Date.now(),
    lastApiSuccessAt: 0,
    lastApiError: null,
    failedSections: {},
    sectionLastSuccessAt: {},
    _apiOffline: false,
    _partialBannerDismissed: false,
    _skelSlowTimer: null,
    projects: [],
    overview: null,
    flow: null,
    wbs: null,
    tasks: [],
    areas: [],
    inflight: null,
    inbox: [],
    milestones: [],
    threads: [],
    devices: [],
    projectParticipants: [],
    people: [],
    peopleSignInEnabled: false, // TEAM-03: GET /api/people sign_in_enabled (owner-only when sign-in required)
    peoplePublicUrl: '',
    peoplePublicUrlConfigured: false,
    peopleIsLoopbackUrl: false,
    peopleUrlWarning: '',
    feedEvents: [],
    // 뷰 상태
    wbsViewMode: 'gantt', // gantt | calendar
    calMode: 'month', // month | week
    calCursorMs: Date.now(),
    taskViewMode: 'kanban', // kanban | matrix | table
    areaViewMode: 'map', // map | baalda | table
    threadViewMode: 'inbox', // inbox | room
    activeThreadId: '',
    roomCategory: 'all', // all | immediate | gate | cross | resolved
    roomPeerFilter: '',
    roomKindFilter: 'all',
    roomNotifyWake: (() => { try { return localStorage.getItem('pt.threads.wake') !== '0'; } catch { return true; } })(), // BB-07: 마지막 응답 에이전트 깨우기 (기본 ON, 로컬 저장)
    failedRoomTurns: {}, // BB-11: 전송 실패한 룸 턴 보존 { [thread_id]: {body, mentions, error, at} }
    bulkThreadMode: false, // BB-07: 다중 스레드 선택 모드
    bulkThreadIds: new Set(), // BB-07: 선택된 thread_id 집합
    qcardSel: {}, // BB-07: qcard 임시 선택 상태 { `${interaction_id}::${qIdx}`: { opts:Set, free:string } }
    threadDetails: {}, // { [thread_id]: { thread, comments } }
    taskAudits: {}, // { [task_id]: audit[] }
    reactions: {}, // { [msgKey]: { agree, review, risk, mine: Set } }
    reactPickerFor: '',
    threadShowLogs: false,
    adrDrawerOpen: false,
    baaldaAreaId: '',
    wbsZoom: 'all', // day | week | all (기본 전체 fit)
    wbsCollapsed: new Set(),
    inflightCollapsed: new Set(),
    areaMapView: { mode: 'fit', scale: 1, tx: 0, ty: 0, graphKey: '' },
    gitGraphView: { mode: 'fit', scale: 1, tx: 0, ty: 0, graphKey: '' },
    topoView: { mode: 'fit', scale: 1, tx: 0, ty: 0, graphKey: '' },
    _panZoomCleanups: [],
    topoZoom: 1,
    topoPaused: false,
    topoPairLinks: true,
    topoBubbles: true,
    topoHideOffline: false,
    pendingSseRefresh: false,
    bridgeMessages: [], // 로컬 직접 발송 & 실시간 수집 메시지
    bridgeUndeliveredOnly: false,
    deviceTableOpen: false,
    // 선택 상태
    selected: null, // { type, id, title, data }
    modalOnSubmit: null,
    _prevModalFocus: null,
    _modalCleanup: null,
    _modalBeforeClose: null,
    _onDevicesUpdated: null,
    // 온보딩 & 헬스 상태 (ONB-R07~R10)
    onboardingOpen: false,
    obRole: (() => { try { return localStorage.getItem('pt.onboarding.role') || 'solo'; } catch { return 'solo'; } })(),
    obExpandedStep: null,
    obStepGuideOpen: null,
    obDraftText: '',
    healthSnap: null,
    pendingEnroll: null,
    _lastGhSyncAt: 0,
    pfExpandedTodos: new Set(),
    selectedTasks: new Set(),
    kanbanCollapsedCols: new Set(),
    kanbanExpandedCols: new Set(),
    mobWbsPane: 'tree', // tree | timeline | calendar
    mobCalSelectedDate: '',
    mobInspSnap: 'half', // peek | half | full
    mobAreaPane: 'cards', // cards | git | baalda
    mobBaaldaTab: 'edit', // edit | view | deny
    mobGitFullscreen: false,
    mobInfExpandedStage: '',
    mobRoomPane: 'list', // list | detail
    mobDevPane: 'cards', // cards | topo
    mobTopoFullscreen: false,
    mobQuadTab: 'immediate', // immediate | gate | cross | resolved
    mobTaskSelectMode: false,
    mobQuickAddOpen: false,
    mobReturnStack: [], // MOB3-R02: 원탭 복귀 스택 [{ tab, scrollTop, label }]
    _mobKindStripOpen: false, // MOB3-R04: 스레드 유형 필터 스트립 펼침 여부
    _mobInboxCount: 0, // MOB3-R02: 통합 액션 센터 긴급 항목 수 (벨 배지 동기화)
    _lastScrollTab: '',
    _lastMainScrollAt: 0,
    _scrollFlushTimer: null,
    mobHaptics: (() => { try { return localStorage.getItem('pt.mob.haptics') === '1'; } catch { return false; } })(),
    mobInstallDismissed: (() => { try { return localStorage.getItem('pt.mob.installDismissed') === '1'; } catch { return false; } })(),
    _mobFocusReturn: new Map(),
    _autoSelecting: false,
    pfFilter: 'all',
    wbsQuickFilter: 'all',
    areaFilter: 'all',
    infStageFilter: 'all',
    infOneWayOnly: false,
    devDeskView: 'all',
    taskFacets: { status: '', priority: '', area: '', assignee: '', host: '', late: false, blockedOnly: false, withPrOnly: false, mineOnly: false },
    _pendingRef: null,
    _suppressHashSync: false,
    _handlingPopstate: false,
    _lastPopstateAt: 0,
    _lastPopstateHash: '',
    _scrollSaveTimer: null,
    sseConnected: false,
    sseSource: null,
    auth: {
      authenticated: false,
      auth_mode: 'none',
      password_enabled: false,
      cloudflare_enabled: false,
      user: null,
      provider: null,
      person_id: null
    },
    currentPersonId: null
  };

  async function setIncludeArchived(next, opts = {}) {
    const val = Boolean(next);
    state.includeArchived = val;
    try { localStorage.setItem('pt.includeArchived', val ? '1' : '0'); } catch {}
    await refreshAll();
    if (opts.reopenMobProjList) {
      const q = document.getElementById('mobProjFilterInput')?.value || '';
      renderMobProjSheetList(q);
    }
    if (opts.reopenMobDrawer) renderMobSidebarDrawer();
  }

  // =========================================================
  // 유틸리티
  // =========================================================
  function esc(v) {
    if (v === null || v === undefined) return '';
    return String(v)
      .replace(/&/g, '&amp;')
      .replace(/</g, '&lt;')
      .replace(/>/g, '&gt;')
      .replace(/"/g, '&quot;')
      .replace(/'/g, '&#39;');
  }

  function isImeComposing(e) {
    if (!e) return false;
    return Boolean(e.isComposing || e.keyCode === 229 || e.which === 229);
  }

  const REF_KIND_ALIASES = Object.freeze({
    task: 'task',
    tasks: 'task',
    milestone: 'milestone',
    milestones: 'milestone',
    ms: 'milestone',
    decision: 'decision',
    decisions: 'decision',
    thread: 'thread',
    threads: 'thread',
    pr: 'pr',
    prs: 'pr',
    inflight: 'pr',
    device: 'device',
    devices: 'device',
    host: 'device',
    person: 'person',
    people: 'person',
    member: 'person',
    area: 'area',
    areas: 'area',
    project: 'project',
    projects: 'project'
  });

  function normalizeRefKind(rawKind) {
    const k = String(rawKind || '').trim().toLowerCase();
    return REF_KIND_ALIASES[k] || '';
  }

  function encodeRefFilter(filter) {
    if (filter === null || filter === undefined || filter === '') return '';
    if (typeof filter === 'string') return filter.trim();
    if (typeof filter !== 'object' || Array.isArray(filter)) return '';
    const cleaned = {};
    Object.keys(filter).sort().forEach(k => {
      const v = filter[k];
      if (v === null || v === undefined || v === '' || v === false) return;
      cleaned[k] = v;
    });
    return Object.keys(cleaned).length ? JSON.stringify(cleaned) : '';
  }

  function parseRefFilter(raw) {
    if (!raw) return {};
    if (typeof raw === 'object' && !Array.isArray(raw)) return { ...raw };
    const s = String(raw).trim();
    if (!s) return {};
    if (s.startsWith('{')) {
      const parsed = parseJsonSafe(s, null);
      if (parsed && typeof parsed === 'object' && !Array.isArray(parsed)) return parsed;
    }
    const out = {};
    try {
      const sp = new URLSearchParams(s);
      sp.forEach((v, k) => {
        if (k === 'late' || k === 'mine' || k === 'mineOnly' || k === 'blockedOnly' || k === 'withPrOnly' || k === 'oneWayOnly') {
          out[k] = v === '1' || v === 'true' || v === '';
        } else {
          out[k] = v;
        }
      });
    } catch {}
    return out;
  }

  function encodeRefExtraAttrs(extraAttrs) {
    if (!extraAttrs) return '';
    if (typeof extraAttrs === 'object' && !Array.isArray(extraAttrs)) {
      return Object.entries(extraAttrs)
        .filter(([k, v]) => /^[a-zA-Z_:][a-zA-Z0-9_.:-]*$/.test(k) && !/^on/i.test(k) && v !== null && v !== undefined && v !== false)
        .map(([k, v]) => (v === true ? ` ${k}` : ` ${k}="${esc(v)}"`))
        .join('');
    }
    if (typeof extraAttrs === 'string') {
      const out = [];
      const re = /([a-zA-Z_:][a-zA-Z0-9_.:-]*)(?:\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s"'=<>`]+)))?/g;
      let m;
      while ((m = re.exec(extraAttrs)) !== null) {
        const k = m[1];
        if (/^on/i.test(k)) continue;
        const v = m[2] ?? m[3] ?? m[4];
        out.push(v === undefined ? ` ${k}` : ` ${k}="${esc(v)}"`);
      }
      return out.join('');
    }
    return '';
  }

  function refHtml({ kind, id, label, filter, cls = '', title = '', extraAttrs = null } = {}) {
    const safeKind = normalizeRefKind(kind);
    const rawId = (id === null || id === undefined) ? '' : String(id).trim();
    const displayLabel = (label !== undefined && label !== null && String(label) !== '') ? String(label) : (rawId || safeKind);
    const baseCls = ['pt-ref', String(cls || '').trim()].filter(Boolean).join(' ');
    const titleAttr = title ? ` title="${esc(title)}"` : '';
    const extraStr = encodeRefExtraAttrs(extraAttrs);
    const encodedFilter = encodeRefFilter(filter);
    const filterAttr = encodedFilter ? ` data-filter="${esc(encodedFilter)}"` : '';
    if (!safeKind) {
      return `<span class="${esc(baseCls)}"${titleAttr}${extraStr}>${esc(displayLabel)}</span>`;
    }
    if (rawId) {
      return `<button type="button" class="${esc(baseCls)}" data-ref="${esc(`${safeKind}:${rawId}`)}"${filterAttr}${titleAttr}${extraStr}>${esc(displayLabel)}</button>`;
    }
    return `<button type="button" class="${esc(baseCls)}" data-list="${esc(safeKind)}"${filterAttr}${titleAttr}${extraStr}>${esc(displayLabel)}</button>`;
  }

  function countHtml({ kind, filter, count, label, cls = '', title = '' } = {}) {
    const safeKind = normalizeRefKind(kind);
    const rawNum = Number(count);
    const n = Number.isFinite(rawNum) ? Math.max(0, Math.floor(rawNum)) : 0;
    const text = (label !== undefined && label !== null && String(label) !== '') ? String(label) : String(n);
    const titleAttr = title ? ` title="${esc(title)}"` : '';
    if (n === 0 || !safeKind) {
      const zeroCls = ['pt-count', 'is-zero', String(cls || '').trim()].filter(Boolean).join(' ');
      return `<span class="${esc(zeroCls)}" aria-disabled="true" data-noref="zero"${titleAttr}>${esc(text)}</span>`;
    }
    const activeCls = ['pt-count', String(cls || '').trim()].filter(Boolean).join(' ');
    const encodedFilter = encodeRefFilter(filter);
    const filterAttr = encodedFilter ? ` data-filter="${esc(encodedFilter)}"` : '';
    return `<button type="button" class="${esc(activeCls)}" data-list="${esc(safeKind)}"${filterAttr}${titleAttr}>${esc(text)}</button>`;
  }

  function safeHttpUrl(raw) {
    if (!raw) return '';
    try {
      const u = new URL(String(raw).trim(), window.location.origin);
      if (u.protocol === 'http:' || u.protocol === 'https:') return u.href;
    } catch {}
    return '';
  }

  function truncText(str, maxChars) {
    const s = String(str || '').trim();
    if (!s || s.length <= maxChars) return s;
    return `${s.slice(0, Math.max(1, maxChars - 1))}…`;
  }

  function truncSvgText(str, maxUnits) {
    const s = String(str || '').trim();
    if (!s) return '';
    let used = 0, out = '';
    for (const ch of s) {
      const w = ch.charCodeAt(0) > 0x2e7f ? 1.55 : 1;
      if (used + w > maxUnits) return `${out.trimEnd()}…`;
      used += w;
      out += ch;
    }
    return s;
  }

  function fmtHumanId(rawId, kind = 'task') {
    const s = String(rawId || '').trim();
    if (!s) return '';
    if (s.length <= 6) return s;
    return `#${s.slice(-5)}`;
  }

  const ICO_SVG_PATHS = Object.freeze({
    alert: '<path d="M10.3 3.9 1.8 18a2 2 0 0 0 1.7 3h17a2 2 0 0 0 1.7-3L13.7 3.9a2 2 0 0 0-3.4 0z"/><path d="M12 9v4"/><path d="M12 17h.01"/>',
    eye: '<path d="M2 12s3.5-7 10-7 10 7 10 7-3.5 7-10 7-10-7-10-7z"/><circle cx="12" cy="12" r="3"/>',
    eyeOff: '<path d="M3 3l18 18"/><path d="M10.6 5.1A10.8 10.8 0 0 1 12 5c6.5 0 10 7 10 7a17 17 0 0 1-2.2 3.2M6.6 6.6A16.4 16.4 0 0 0 2 12s3.5 7 10 7c1.8 0 3.4-.5 4.8-1.3"/><path d="M9.9 9.9a3 3 0 0 0 4.2 4.2"/>',
    rocket: '<path d="M14 4c3-2 7-2 7-2s0 4-2 7l-7 9-5-5 7-9z"/><path d="M7 14l-3 7 7-3"/><path d="M15 9h.01"/>',
    box: '<path d="M21 8.5v7a2 2 0 0 1-1 1.7l-7 4a2 2 0 0 1-2 0l-7-4a2 2 0 0 1-1-1.7v-7a2 2 0 0 1 1-1.7l7-4a2 2 0 0 1 2 0l7 4a2 2 0 0 1 1 1.7z"/><path d="M3.3 7.3 12 12l8.7-4.7M12 22V12"/>',
    check: '<path d="M20 6 9 17l-5-5"/>',
    target: '<circle cx="12" cy="12" r="9"/><circle cx="12" cy="12" r="5"/><circle cx="12" cy="12" r="1"/>',
    shield: '<path d="M12 22s8-3.5 8-10V5l-8-3-8 3v7c0 6.5 8 10 8 10z"/><path d="m9 12 2 2 4-4"/>',
    link: '<path d="M10 13a5 5 0 0 0 7.5.5l3-3a5 5 0 0 0-7-7l-1.7 1.7"/><path d="M14 11a5 5 0 0 0-7.5-.5l-3 3a5 5 0 0 0 7 7l1.7-1.7"/>',
    chat: '<path d="M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z"/>',
    plug: '<path d="M9 7V2M15 7V2"/><path d="M7 7h10v4a5 5 0 0 1-10 0V7z"/><path d="M12 16v6"/>',
    folder: '<path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z"/>',
    phone: '<path d="M22 16.9v3a2 2 0 0 1-2.2 2 19.8 19.8 0 0 1-8.6-3.1 19.5 19.5 0 0 1-6-6A19.8 19.8 0 0 1 2.1 4.2 2 2 0 0 1 4.1 2h3a2 2 0 0 1 2 1.7l.7 3.7a2 2 0 0 1-.6 1.9l-1.3 1.3a16 16 0 0 0 6 6l1.3-1.3a2 2 0 0 1 1.9-.6l3.7.7a2 2 0 0 1 1.7 2z"/>',
    lock: '<rect x="4" y="11" width="16" height="10" rx="2"/><path d="M8 11V7a4 4 0 0 1 8 0v4"/>',
    book: '<path d="M4 19.5A2.5 2.5 0 0 1 6.5 17H20V2H6.5A2.5 2.5 0 0 0 4 4.5z"/><path d="M4 19.5A2.5 2.5 0 0 0 6.5 22H20v-5"/>',
    bolt: '<path d="M13 2 3 14h8l-1 8 11-14h-8z"/>',
    bell: '<path d="M18 8a6 6 0 0 0-12 0c0 7-3 9-3 9h18s-3-2-3-9"/><path d="M13.7 21a2 2 0 0 1-3.4 0"/>',
    stethoscope: '<path d="M5 3v5a5 5 0 0 0 10 0V3"/><path d="M10 13v3a5 5 0 0 0 10 0v-2"/><circle cx="20" cy="12" r="2"/>',
    clipboard: '<rect x="5" y="4" width="14" height="18" rx="2"/><path d="M9 4a2 2 0 0 1 2-2h2a2 2 0 0 1 2 2v2H9z"/><path d="M9 11h6M9 15h6"/>',
    radio: '<circle cx="12" cy="12" r="2"/><path d="M7.8 7.8a6 6 0 0 0 0 8.4M16.2 7.8a6 6 0 0 1 0 8.4M4.9 4.9a10 10 0 0 0 0 14.2M19.1 4.9a10 10 0 0 1 0 14.2"/>',
    pin: '<path d="M20 10c0 6-8 12-8 12S4 16 4 10a8 8 0 1 1 16 0z"/><circle cx="12" cy="10" r="3"/>',
    clock: '<circle cx="12" cy="12" r="9"/><path d="M12 7v5l3 3"/>',
    user: '<circle cx="12" cy="8" r="4"/><path d="M4 21a8 8 0 0 1 16 0"/>',
    gear: '<circle cx="12" cy="12" r="3"/><path d="M12 2v3M12 19v3M4.9 4.9l2.1 2.1M17 17l2.1 2.1M2 12h3M19 12h3M4.9 19.1 7 17M17 7l2.1-2.1"/>',
    search: '<circle cx="11" cy="11" r="8"/><path d="m21 21-4.3-4.3"/>',
    sparkle: '<path d="M12 3l1.8 5.2L19 10l-5.2 1.8L12 17l-1.8-5.2L5 10l5.2-1.8z"/><path d="M19 15l.8 2.2L22 18l-2.2.8L19 21l-.8-2.2L16 18l2.2-.8z"/>',
    warn: '<path d="M12 3 2 21h20z"/><path d="M12 9v5M12 17.5h.01"/>',
    globe: '<circle cx="12" cy="12" r="9"/><path d="M3 12h18M12 3a14 14 0 0 1 0 18M12 3a14 14 0 0 0 0 18"/>',
    laptop: '<rect x="4" y="4" width="16" height="11" rx="2"/><path d="M2 20h20"/>',
    network: '<circle cx="6" cy="6" r="2.5"/><circle cx="18" cy="6" r="2.5"/><circle cx="12" cy="18" r="2.5"/><path d="M8.2 7.2h7.6M7.3 8.1l3.4 7.8M16.7 8.1l-3.4 7.8"/>',
    flag: '<path d="M5 22V4c4-2 7 2 11 0v10c-4 2-7-2-11 0"/>',
    calendar: '<rect x="3" y="5" width="18" height="16" rx="2"/><path d="M8 3v4M16 3v4M3 10h18"/>',
    layers: '<path d="m12 2 9 5-9 5-9-5z"/><path d="m3 12 9 5 9-5M3 17l9 5 9-5"/>',
    branch: '<circle cx="6" cy="6" r="2.5"/><circle cx="6" cy="18" r="2.5"/><circle cx="18" cy="8" r="2.5"/><path d="M6 8.5v7M18 10.5c0 4-4 5-9 5"/>',
    trash: '<path d="M3 6h18M8 6V4h8v2M6 6l1 15h10l1-15M10 11v6M14 11v6"/>',
    sun: '<circle cx="12" cy="12" r="4"/><path d="M12 2v2M12 20v2M4.9 4.9l1.4 1.4M17.7 17.7l1.4 1.4M2 12h2M20 12h2M6.3 17.7l-1.4 1.4M19.1 4.9l-1.4 1.4"/>',
    moon: '<path d="M21 12.8A9 9 0 1 1 11.2 3a7 7 0 0 0 9.8 9.8z"/>',
    apple: '<path d="M12 7c1.5-2 4-2.5 5-1-.5 4.5 1 8 1 12-1 2.5-3.5 4-6 4s-5-1.5-6-4c0-4 1.5-7.5 1-12 1-1.5 3.5-1 5 1z"/><path d="M12 7c0-2 1-4 3-5"/>',
    linux: '<path d="M9 4c3-2 7 0 7 5v4l2 6c-2 2-9 2-11 0l2-6V8c0-2 0-3 0-4z"/><path d="M9 10h.01M15 10h.01M10 13h4M8 21h8"/>',
    windows: '<rect x="3" y="4" width="8" height="7" rx="1"/><rect x="13" y="4" width="8" height="7" rx="1"/><rect x="3" y="13" width="8" height="7" rx="1"/><rect x="13" y="13" width="8" height="7" rx="1"/>',
    handshake: '<path d="m8 12-4 4 3 3 4-4"/><path d="m16 12 4 4-3 3-4-4"/><path d="M7 11l3-3a2 2 0 0 1 3 0l4 4-3 3-4-4-3 3z"/>',
    barrier: '<path d="M4 7h16M4 17h16M7 7v10M12 7v10M17 7v10"/>',
    edit: '<path d="M12 20h9"/><path d="M16.5 3.5a2.1 2.1 0 0 1 3 3L7 19l-4 1 1-4z"/>',
    megaphone: '<path d="M3 11v3l4 1v-5z"/><path d="M7 10 20 4v16l-13-6"/><path d="M10 15v4a2 2 0 0 0 4 0v-3"/>',
    party: '<path d="M5 15 3 21l6-2-4-4z"/><path d="M8 14c2-5 7-8 13-9-1 6-4 11-9 13z"/><path d="M14 6l1-2M18 9l2-1M10 4l1 2M5 9l2 1"/>',
    snooze: '<path d="M4 4h7l-7 7h7"/><path d="M14 10h6l-6 6h6"/>',
    file: '<path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z"/><path d="M14 2v6h6"/>',
    info: '<circle cx="12" cy="12" r="9"/><path d="M12 11v6M12 7h.01"/>',
  });

  function icoSvg(name, size = 14) {
    const s = Math.max(10, Number(size) || 14);
    const inner = ICO_SVG_PATHS[name] || '<circle cx="12" cy="12" r="8"/><circle cx="12" cy="12" r="1.6" fill="currentColor" stroke="none"/>';
    return `<svg class="ico-svg" width="${s}" height="${s}" viewBox="0 0 24 24" aria-hidden="true">${inner}</svg>`;
  }

  function fmtMilestoneLabel(m, maxLen = 22, { compactShortId = false } = {}) {
    if (!m) return '';
    const id = String(m.milestone_id || '').trim();
    const shortId = fmtHumanId(id, 'milestone');
    const title = String(m.title || '').trim();
    const raw = compactShortId ? shortId : (title ? `${shortId} ${title}` : shortId);
    return truncText(raw, maxLen);
  }

  function qs(params) {
    const sp = new URLSearchParams();
    Object.entries(params || {}).forEach(([k, v]) => {
      if (v !== null && v !== undefined && v !== '') sp.set(k, String(v));
    });
    const s = sp.toString();
    return s ? `?${s}` : '';
  }

  function fmtCompactTokens(n) {
    const v = Number(n || 0);
    if (v >= 1_000_000) return `${(v / 1_000_000).toFixed(1)}M`;
    if (v >= 1_000) return `${(v / 1_000).toFixed(1)}k`;
    return String(Math.round(v));
  }

  function fmtUsd(v) {
    const n = Number(v || 0);
    if (n === 0) return '$0';
    if (n < 0.01) return `$${n.toFixed(4)}`;
    return `$${n.toFixed(2)}`;
  }

  const HM_INLINE_EMPTY_IDLE_MS = 2 * 60 * 1000;

  function userHoldsUi() {
    if (state._lastMainScrollAt && (Date.now() - state._lastMainScrollAt) < 1500) {
      if (!state._scrollFlushTimer) {
        state._scrollFlushTimer = setTimeout(() => {
          state._scrollFlushTimer = null;
          flushPendingSseRefresh();
        }, 1600);
      }
      return true;
    }
    const ae = document.activeElement;
    if (ae && ae !== document.body && (ae.tagName === 'INPUT' || ae.tagName === 'TEXTAREA' || ae.tagName === 'SELECT' || ae.isContentEditable)) {
      const isInlineInp = Boolean(
        (ae.matches && ae.matches('.hm-inline-inp'))
        || (ae.classList && ae.classList.contains && ae.classList.contains('hm-inline-inp'))
      );
      if (isInlineInp && !String(ae.value || '').trim()) {
        const slot = ae.closest && ae.closest('.hm-inline-slot');
        const rawTouched = slot
          ? ((slot.dataset && slot.dataset.lastTouchedAt !== undefined)
              ? slot.dataset.lastTouchedAt
              : (slot.getAttribute && slot.getAttribute('data-last-touched-at')))
          : undefined;
        const touchedAt = Number(rawTouched);
        const isStaleEmpty = rawTouched !== undefined && rawTouched !== null
          && String(rawTouched).trim() !== ''
          && Number.isFinite(touchedAt) && touchedAt > 0
          && (Date.now() - touchedAt) >= HM_INLINE_EMPTY_IDLE_MS;
        if (!isStaleEmpty) return true;
      } else {
        return true;
      }
    }
    const sel = window.getSelection && window.getSelection();
    return Boolean(sel && sel.rangeCount && !sel.isCollapsed && String(sel).trim().length > 0);
  }

  function hasUnsavedReplyDraft() {
    if (typeof document === 'undefined' || typeof document.querySelectorAll !== 'function') return false;
    const isHidden = el => !el || el.hidden || (typeof el.closest === 'function' && Boolean(el.closest('[hidden]')));
    const els = document.querySelectorAll('#roomMsgInput, #bulkMsgInput, #inlineRejectInput, #inspBridgeText, #thrResText, .hm-inline-inp');
    if (els) {
      for (const el of els) {
        if (isHidden(el)) continue;
        if (typeof el.value === 'string' && el.value.trim().length > 0) return true;
      }
    }
    const slots = document.querySelectorAll('.hm-inline-slot');
    if (slots) {
      const now = Date.now();
      let hasActiveEmptySlot = false;
      for (const slot of slots) {
        if (isHidden(slot)) continue;
        const hasMode = Boolean(slot.dataset && String(slot.dataset.mode || '').trim().length > 0);
        const hasContent = (typeof slot.innerHTML === 'string' && slot.innerHTML.trim().length > 0)
          || Boolean(slot.children && slot.children.length > 0)
          || (typeof slot.textContent === 'string' && slot.textContent.trim().length > 0);
        if (!hasMode && !hasContent) continue;
        const rawTouched = slot.dataset ? slot.dataset.lastTouchedAt : undefined;
        const touchedAt = Number(rawTouched);
        if (rawTouched === undefined || rawTouched === null || String(rawTouched).trim() === '' || !Number.isFinite(touchedAt) || touchedAt <= 0) {
          if (slot.dataset) slot.dataset.lastTouchedAt = String(now);
          hasActiveEmptySlot = true;
          continue;
        }
        if ((now - touchedAt) < HM_INLINE_EMPTY_IDLE_MS) {
          hasActiveEmptySlot = true;
          continue;
        }
        slot.hidden = true;
        slot.innerHTML = '';
        if (slot.dataset) {
          delete slot.dataset.mode;
          delete slot.dataset.lastTouchedAt;
        }
      }
      if (hasActiveEmptySlot) return true;
    }
    return false;
  }

  function flushPendingSseRefresh() {
    if (!state.pendingSseRefresh || userHoldsUi() || hasUnsavedReplyDraft()) return;
    state.pendingSseRefresh = false;
    refreshAll();
  }

  function parseList(val) {
    if (Array.isArray(val)) return val;
    if (!val) return [];
    try { const p = JSON.parse(val); return Array.isArray(p) ? p : []; } catch { return []; }
  }

  function parseJsonSafe(val, fallback = null) {
    if (val === null || val === undefined || val === '') return fallback;
    if (typeof val === 'object') return val;
    try { return JSON.parse(String(val)); } catch { return fallback; }
  }

  function isRawAreaUlid(v) {
    return /^AREA-[0-9A-Z]{8,}$/i.test(String(v || '').trim());
  }

  function resolveAreaNames(thr) {
    const related = parseList(thr && thr.related_areas);
    const raw = [thr && (thr.area_name || thr.area_id), ...related].filter(Boolean);
    const explicitNames = Array.isArray(thr && thr.related_area_names) ? thr.related_area_names : [];
    const names = [...explicitNames, ...raw].filter(Boolean).map(v => {
      const hit = (state.areas || []).find(a => a.area_id === v || a.name === v);
      return (hit && hit.name) || v;
    });
    const dedup = [...new Set(names.map(v => String(v)))];
    const humanNames = dedup.filter(v => !isRawAreaUlid(v));
    return humanNames.length ? humanNames : dedup;
  }

  function isHumanAssignedTask(t) {
    if (!t || typeof t !== 'object') return false;
    if (String(t.assignee_kind || '').trim().toLowerCase() === 'human') return true;
    if (t.assignee_is_human === true) return true;
    if (String(t.assignee_person_id || '').trim()) return true;
    return false;
  }

  function hasTaskAssignee(t) {
    if (!t || typeof t !== 'object') return false;
    if (String(t.assignee_person_id || '').trim()) return true;
    if (String(t.assignee_id || '').trim()) return true;
    return false;
  }

  function getCurrentPersonId() {
    const direct = String(state.currentPersonId || '').trim();
    if (direct) return direct;
    const authPid = String((state.auth && (state.auth.person_id || state.auth.member_person_id)) || '').trim();
    if (authPid) return authPid;
    if (state.auth && state.auth.user && typeof state.auth.user === 'object') {
      const userPid = String(state.auth.user.person_id || '').trim();
      if (userPid) return userPid;
    }
    return 'owner';
  }

  function isTaskAssignedToMe(t) {
    if (!t || typeof t !== 'object') return false;
    if (!isHumanAssignedTask(t)) return false;
    return String(t.assignee_person_id || '').trim() === getCurrentPersonId();
  }

  function lookupPersonDisplayName(personId) {
    const pid = String(personId || '').trim();
    if (!pid) return '';
    if (pid === 'owner') return '대표';
    const hit = (Array.isArray(state.people) ? state.people : []).find(p => p && String(p.person_id || p.id || '').trim() === pid);
    return (hit && String(hit.display_name || hit.name || '').trim()) || pid;
  }

  function isAreaCommitLate(a) {
    if (!a || typeof a !== 'object') return false;
    return String(a.branch_state || '').trim().toLowerCase() === 'drift_warn'
      || Number(a.area_violation || 0) !== 0
      || Number(a.drift_count || 0) > 0
      || Number(a.behind_main || 0) > 0
      || Number(a.behind_by || 0) > 0;
  }

  function getActiveHumanPeople(projectId = '') {
    const list = [{ value: 'human:owner', person_id: 'owner', label: '대표', sub: '소유자' }];
    const seen = new Set(['owner']);
    (Array.isArray(state.people) ? state.people : []).forEach(p => {
      if (!p || typeof p !== 'object') return;
      if (String(p.status || '').trim().toLowerCase() === 'removed') return;
      const pid = String(p.person_id || p.id || '').trim();
      if (!pid || seen.has(pid)) return;
      if (projectId && Array.isArray(p.projects) && p.projects.length > 0) {
        const hasAccess = p.projects.some(pr => pr && String(pr.project_id || '') === String(projectId));
        if (!hasAccess) return;
      }
      seen.add(pid);
      const label = String(p.display_name || p.name || pid).trim();
      list.push({ value: `human:${pid}`, person_id: pid, label, sub: '사람' });
    });
    return list;
  }

  function getActiveAgentAssignees(projectId = '') {
    const list = [];
    const seen = new Set();
    const push = (peerId, label, sub) => {
      const id = String(peerId || '').trim();
      if (!id || seen.has(id)) return;
      seen.add(id);
      list.push({ value: `agent:${id}`, peer_id: id, label: String(label || id).trim(), sub: String(sub || '').trim() });
    };
    (Array.isArray(state.projectParticipants) ? state.projectParticipants : []).forEach(row => {
      if (projectId && row.project_id && row.project_id !== projectId) return;
      const peerId = row.peer_id || row.peerId || row.id || '';
      if (!peerId) return;
      push(peerId, row.display_name || row.displayName || row.name || peerId, row.host || row.device_host || '');
    });
    (Array.isArray(state.devices) ? state.devices : []).forEach(d => {
      (d.members || []).forEach(m => {
        if (m && m.peer_id) push(m.peer_id, m.display_name || m.peer_id, d.display_name || d.host_id || d.host || '');
      });
    });
    return list;
  }

  function getTaskAssigneeValue(t) {
    if (!t || typeof t !== 'object') return '';
    if (isHumanAssignedTask(t)) {
      const pid = String(t.assignee_person_id || '').trim();
      return pid ? `human:${pid}` : '';
    }
    const aid = String(t.assignee_id || '').trim();
    return aid ? `agent:${aid}` : '';
  }

  function parseAssigneeSelection(rawValue) {
    const raw = String(rawValue ?? '').trim();
    if (!raw || raw === 'none') return { kind: null, assignee_id: null, assignee_person_id: null };
    if (raw.startsWith('human:')) {
      const pid = raw.slice(6).trim();
      return pid ? { kind: 'human', assignee_id: null, assignee_person_id: pid } : { kind: null, assignee_id: null, assignee_person_id: null };
    }
    if (raw.startsWith('agent:')) {
      const aid = raw.slice(6).trim();
      return aid ? { kind: 'agent', assignee_id: aid, assignee_person_id: null } : { kind: null, assignee_id: null, assignee_person_id: null };
    }
    return { kind: 'agent', assignee_id: raw, assignee_person_id: null };
  }

  function buildAssigneePatchPayload(rawValue) {
    const parsed = parseAssigneeSelection(rawValue);
    if (parsed.kind === 'human') {
      return { assignee_kind: 'human', assignee_person_id: parsed.assignee_person_id };
    }
    if (parsed.kind === 'agent') {
      return { assignee_kind: 'agent', assignee_id: parsed.assignee_id };
    }
    return { assignee_kind: null, assignee_id: null, assignee_person_id: null };
  }

  function buildAssigneeSelectOptionsHtml(projectId = '', selectedValue = '', opts = {}) {
    const cur = String(selectedValue || '').trim();
    const humans = getActiveHumanPeople(projectId);
    const agents = getActiveAgentAssignees(projectId);
    const includeUnassigned = opts.includeUnassigned !== false;
    const unassignedLabel = opts.unassignedLabel || '담당 없음';
    const curMatched = !cur
      || humans.some(h => h.value === cur)
      || agents.some(a => a.value === cur);
    const fallbackExtra = (!curMatched && cur)
      ? `<option value="${esc(cur)}" selected>${esc(cur.replace(/^(human|agent):/, ''))}</option>`
      : '';
    const humanOpts = humans.map(h => `<option value="${esc(h.value)}" ${cur === h.value ? 'selected' : ''}>${esc(h.label)}${h.person_id === 'owner' ? ' (소유자)' : ''}</option>`).join('');
    const agentOpts = agents.map(a => `<option value="${esc(a.value)}" ${cur === a.value ? 'selected' : ''}>${esc(a.label)}${a.sub ? ` · ${esc(a.sub)}` : ''}</option>`).join('');
    return [
      includeUnassigned ? `<option value="" ${!cur ? 'selected' : ''}>${esc(unassignedLabel)}</option>` : '',
      fallbackExtra,
      `<optgroup label="사람">${humanOpts}</optgroup>`,
      agents.length ? `<optgroup label="에이전트">${agentOpts}</optgroup>` : ''
    ].join('');
  }

  function formatTaskAssigneeHtml(t, opts = {}) {
    if (!t || typeof t !== 'object') return '<b>담당자 미정</b>';
    if (isHumanAssignedTask(t)) {
      const label = resolvePeerDisplayName(t.assignee_person_id || t.assignee_person || t.assignee_name || '', t);
      return `<span class="pt-human-assignee" title="사람 담당"><span class="badge pt-human-badge">사람</span> <b>${esc(label)}</b></span>`;
    }
    if (t.assignee_host || t.assignee_id) {
      const hostTxt = t.assignee_host || (opts.dashForMissingHost ? '-' : '미배정');
      return `${esc(hostTxt)} · <b>${esc(resolvePeerDisplayName(t.assignee_id || '', t))}</b>`;
    }
    return '<b>담당자 미정</b>';
  }

  function isUnassignedRunError(err) {
    const msg = String((err && err.message) || err || '');
    return /누가 할지|담당.*먼저|unassigned/i.test(msg);
  }

  function openAssignBeforeRunModal(task, opts = {}) {
    const tid = String((task && task.task_id) || '').trim();
    if (!tid) return;
    const pid = String((task && task.project_id) || state.projectId || '');
    const titleTxt = String((task && task.title) || tid);
    const initialErr = String((opts && opts.initialError) || '');
    const selHtml = buildAssigneeSelectOptionsHtml(pid, '', { unassignedLabel: '담당자 선택...' });
    const bodyHtml = `
      <div class="pt-assign-run-box">
        <p class="pt-assign-run-msg">누가 할지 먼저 정해 주세요</p>
        <p class="muted" style="font-size:12px;margin:0">${esc(fmtHumanId(tid, 'task'))} · ${esc(titleTxt)}</p>
        <div class="f-group" style="margin-top:8px">
          <label for="assignBeforeRunSel">담당자</label>
          <select id="assignBeforeRunSel" required>${selHtml}</select>
        </div>
        <div id="assignBeforeRunErr" class="pt-inline-err" role="alert" ${initialErr ? '' : 'hidden'}>${esc(initialErr)}</div>
      </div>
    `;
    const onSubmit = async () => {
      const sel = document.getElementById('assignBeforeRunSel');
      const errEl = document.getElementById('assignBeforeRunErr');
      const rawVal = String((sel && sel.value) || '').trim();
      const parsed = parseAssigneeSelection(rawVal);
      if (!parsed.kind) {
        if (errEl) {
          errEl.textContent = '누가 할지 먼저 정해 주세요.';
          errEl.hidden = false;
        }
        sel?.focus();
        throw new Error('__INLINE_HANDLED__');
      }
      if (errEl) { errEl.textContent = ''; errEl.hidden = true; }
      const bodyPayload = {
        status: 'running',
        actor: 'human',
        ...buildAssigneePatchPayload(rawVal)
      };
      try {
        const r = await api(`/api/tasks/${encodeURIComponent(tid)}/transition`, {
          method: 'POST',
          body: JSON.stringify(bodyPayload)
        });
        const label = parsed.kind === 'human'
          ? lookupPersonDisplayName(parsed.assignee_person_id)
          : resolvePeerDisplayName(parsed.assignee_id);
        toast(`${fmtHumanId(tid, 'task')} · ${label} 담당으로 시작했습니다`, 'ok', undoToastAction(r?._undoEntryId));
        closeModal();
        if (typeof opts.onSuccess === 'function') await opts.onSuccess(r);
        else await refreshAll();
      } catch (err) {
        const msg = String((err && err.message) || '시작 처리에 실패했습니다.');
        if (errEl) { errEl.textContent = msg; errEl.hidden = false; }
        throw new Error('__INLINE_HANDLED__');
      }
    };
    openModal('담당 정하고 시작', bodyHtml, async () => {
      try {
        await onSubmit();
      } catch (err) {
        if (err && err.message === '__INLINE_HANDLED__') return false;
        throw err;
      }
    });
    const okBtn = document.getElementById('btnSubmitModal');
    if (okBtn) okBtn.textContent = '담당 정하고 시작';
  }

  async function transitionTaskWithAssigneeGuard(task, targetStatus, opts = {}) {
    const tid = String((task && task.task_id) || opts.taskId || '').trim();
    if (!tid) return null;
    const normSt = String(targetStatus || '').trim().toLowerCase();
    const resolvedTask = task || (Array.isArray(state.tasks) ? state.tasks.find(x => x.task_id === tid) : null) || { task_id: tid };
    if (normSt === 'running' && !hasTaskAssignee(resolvedTask)) {
      if (typeof opts.onNeedAssignee === 'function') {
        opts.onNeedAssignee(resolvedTask);
      } else {
        openAssignBeforeRunModal(resolvedTask, opts);
      }
      return { prompted: true };
    }
    try {
      const r = await api(`/api/tasks/${encodeURIComponent(tid)}/transition`, {
        method: 'POST',
        body: JSON.stringify({ status: normSt, actor: 'human' })
      });
      if (typeof opts.onSuccess === 'function') await opts.onSuccess(r);
      return r;
    } catch (err) {
      if (normSt === 'running' && err && err.status === 400 && isUnassignedRunError(err)) {
        if (typeof opts.onNeedAssignee === 'function') {
          opts.onNeedAssignee(resolvedTask, err.message);
        } else {
          openAssignBeforeRunModal(resolvedTask, { ...opts, initialError: err.message });
        }
        return { prompted: true };
      }
      throw err;
    }
  }

  function resolvePeerDisplayName(idOrName, task = null) {
    if (task && isHumanAssignedTask(task)) {
      const explicit = String(task.assignee_person || task.assignee_name || '').trim();
      if (explicit) return explicit;
      const pid = String(task.assignee_person_id || '').trim();
      if (pid) return lookupPersonDisplayName(pid);
      return '사람';
    }
    if (task && task.assignee_name) return String(task.assignee_name);
    const id = String(idOrName || '').trim();
    if (!id) return '미할당';
    const low = id.toLowerCase();
    if (low === 'human' || low === 'pm' || id === '대표') return '대표 (PM)';
    if (low === 'owner') return '대표';
    for (const d of (state.devices || [])) {
      for (const m of (d.members || [])) {
        if (m.peer_id === id || m.agent_id === id || m.display_name === id) {
          return m.display_name || m.peer_id || id;
        }
      }
    }
    const member = (state.members || []).find(m => m.peer_id === id || m.agent_id === id || m.display_name === id);
    return (member && (member.display_name || member.name)) || id;
  }

  function humanRoleLabel(role) {
    const key = String(role || 'coder').trim().toLowerCase();
    const map = {
      openbot: '오픈봇 에이전트',
      hermes: '리서치·에이전트',
      peer: '리드 에이전트',
      reporter: '원격 리포터',
      worker: '실행 워커',
      coder: '개발 코더',
      verifier: '검증 에이전트',
      reviewer: '리뷰어',
      lead: '리드 에이전트'
    };
    return map[key] || String(role || '참여자');
  }

  function isTaskProgressDoneStatus(st) {
    const s = String(st || '').trim();
    return s === 'done' || s === 'human_closed';
  }

  function readHubProgress(obj, { doneKey = 'done_count', totalKey = 'total_count', pctKey = 'pct' } = {}) {
    const src = obj && typeof obj === 'object' ? obj : {};
    const done = Math.max(0, Number(src[doneKey] ?? 0) || 0);
    const total = Math.max(0, Number(src[totalKey] ?? 0) || 0);
    const rawPct = src[pctKey];
    const pct = (rawPct !== undefined && rawPct !== null && Number.isFinite(Number(rawPct)))
      ? Math.max(0, Math.min(100, Math.round(Number(rawPct))))
      : (total > 0 ? Math.round((done / total) * 100) : 0);
    return { done, total, pct };
  }

  function fmtMilestoneProgressLabel(obj) {
    const mp = readHubProgress(obj);
    return mp.total === 0 ? '할일 없음' : `${mp.pct}% (${mp.done}/${mp.total})`;
  }

  function resolveHubInboxCount(overview, inboxItems, fallbackCount = 0) {
    const kpiRaw = overview && overview.kpi ? overview.kpi.inbox_count : undefined;
    if (kpiRaw !== undefined && kpiRaw !== null && kpiRaw !== '' && Number.isFinite(Number(kpiRaw))) {
      return Math.max(0, Math.floor(Number(kpiRaw)));
    }
    if (Array.isArray(inboxItems)) return inboxItems.length;
    return Math.max(0, Math.floor(Number(fallbackCount) || 0));
  }

  function isHubAutoBlockerForBlockedTask(th, tasks) {
    if (!th || th.created_by !== 'teamd' || th.kind !== 'blocker') return false;
    const tid = th.task_id;
    if (!tid) return false;
    const list = Array.isArray(tasks) ? tasks : [];
    return list.some(tk => tk && tk.task_id === tid && tk.status === 'blocked');
  }

  function resolveBlockReasonLabel(obj) {
    const raw = obj && (obj.block_reason ?? (obj.meta && obj.meta.block_reason));
    const txt = String(raw ?? '').trim();
    return txt || '이유 없음';
  }

  const VALID_MILESTONE_HEALTHS = new Set(['done', 'no_date', 'late', 'at_risk', 'on_track', 'planned']);
  const DEVICE_PRESENCE_ONLINE_MS = 2 * 60 * 1000;
  const DEVICE_PRESENCE_SLOW_MS = 10 * 60 * 1000;
  const VALID_DEVICE_PRESENCES = new Set(['online', 'slow', 'silent', 'never', 'revoked']);
  const ACTIVE_TASK_STATUS_SET = new Set(['dispatched', 'accepted', 'running', 'verifying']);

  function isDeviceRevoked(d) {
    return Boolean(d && (
      String(d.status || '').trim().toLowerCase() === 'revoked'
      || String(d.presence || '').trim().toLowerCase() === 'revoked'
    ));
  }

  function resolveDevicePresence(d, nowMs = Date.now()) {
    if (!d || typeof d !== 'object') {
      return { presence: 'never', ageMs: null, silentMinutes: null, hasHubPresence: false };
    }
    if (isDeviceRevoked(d)) {
      return { presence: 'revoked', ageMs: null, silentMinutes: null, hasHubPresence: true };
    }
    const raw = String(d.presence || '').trim().toLowerCase();
    if (VALID_DEVICE_PRESENCES.has(raw) && raw !== 'revoked') {
      const ageMs = (d.age_ms !== null && d.age_ms !== undefined && d.age_ms !== '' && Number.isFinite(Number(d.age_ms)))
        ? Math.max(0, Number(d.age_ms))
        : null;
      let silentMinutes = (d.silent_minutes !== null && d.silent_minutes !== undefined && d.silent_minutes !== '' && Number.isFinite(Number(d.silent_minutes)))
        ? Math.max(0, Math.floor(Number(d.silent_minutes)))
        : null;
      if (raw === 'silent' && silentMinutes === null && ageMs !== null) {
        silentMinutes = Math.floor(ageMs / 60000);
      }
      return { presence: raw, ageMs, silentMinutes, hasHubPresence: true };
    }
    const ts = Number(d.last_seen_at || 0);
    if (!Number.isFinite(ts) || ts <= 0) {
      return { presence: 'never', ageMs: null, silentMinutes: null, hasHubPresence: false };
    }
    const ageMs = Math.max(0, nowMs - ts);
    if (ageMs <= DEVICE_PRESENCE_ONLINE_MS) {
      return { presence: 'online', ageMs, silentMinutes: null, hasHubPresence: false };
    }
    if (ageMs <= DEVICE_PRESENCE_SLOW_MS) {
      return { presence: 'slow', ageMs, silentMinutes: null, hasHubPresence: false };
    }
    return { presence: 'silent', ageMs, silentMinutes: Math.floor(ageMs / 60000), hasHubPresence: false };
  }

  function isDeviceOnline(d, nowMs = Date.now()) {
    if (!d || isDeviceRevoked(d)) return false;
    return resolveDevicePresence(d, nowMs).presence === 'online';
  }

  function resolveMemberHostPresence(p, nowMs = Date.now()) {
    if (!p || typeof p !== 'object') {
      return { presence: 'never', ageMs: null, silentMinutes: null, hasHubPresence: false };
    }
    const raw = String(p.host_presence || p.presence || '').trim().toLowerCase();
    if (VALID_DEVICE_PRESENCES.has(raw)) {
      return resolveDevicePresence({
        status: p.host_status || (raw === 'revoked' ? 'revoked' : 'active'),
        presence: raw,
        age_ms: p.host_age_ms ?? p.age_ms,
        silent_minutes: p.host_silent_minutes ?? p.silent_minutes,
        last_seen_at: p.host_last_seen_at ?? p.last_seen_at,
      }, nowMs);
    }
    const dev = p.host_id && typeof state !== 'undefined'
      ? (state.devices || []).find(d => d && d.host_id === p.host_id)
      : null;
    if (dev) return resolveDevicePresence(dev, nowMs);
    return resolveDevicePresence({
      status: p.host_status || 'active',
      last_seen_at: p.host_last_seen_at ?? p.last_seen_at,
    }, nowMs);
  }

  function devicePresenceMeta(d, nowMs = Date.now()) {
    const p = resolveDevicePresence(d, nowMs);
    if (p.presence === 'revoked') return { ...p, cls: 'danger', dot: '', lbl: '해지됨', quiet: false };
    if (p.presence === 'online') return { ...p, cls: 'ok', dot: 'ok', lbl: '정상 작동 중', quiet: false };
    if (p.presence === 'slow') return { ...p, cls: 'warn', dot: 'warn', lbl: '응답 지연', quiet: false };
    if (p.presence === 'silent') {
      const el = p.silentMinutes !== null ? formatElapsedKo(p.silentMinutes, 'minutes') : '';
      const lbl = el ? (el === '방금' ? '방금 신호 없음' : `${el}째 신호 없음`) : '신호 없음';
      return { ...p, cls: 'warn', dot: 'warn', lbl, quiet: true };
    }
    return { ...p, cls: 'warn', dot: 'stale', lbl: '아직 신호 없음', quiet: true };
  }

  function summarizeDevicePresence(devices, kpi = null, nowMs = Date.now()) {
    const live = (Array.isArray(devices) ? devices : []).filter(d => !isDeviceRevoked(d));
    const counts = { online: 0, slow: 0, silent: 0, never: 0, total: live.length };
    live.forEach(d => {
      const pres = resolveDevicePresence(d, nowMs).presence;
      if (pres === 'online') counts.online += 1;
      else if (pres === 'slow') counts.slow += 1;
      else if (pres === 'silent') counts.silent += 1;
      else if (pres === 'never') counts.never += 1;
    });
    const readNum = (obj, key) => (obj && obj[key] !== null && obj[key] !== undefined && obj[key] !== '' && Number.isFinite(Number(obj[key])))
      ? Math.max(0, Math.floor(Number(obj[key])))
      : null;
    if (kpi && typeof kpi === 'object') {
      const hasHubCounts = readNum(kpi, 'online_devices') !== null
        && readNum(kpi, 'total_devices') !== null
        && (readNum(kpi, 'slow_devices') !== null || readNum(kpi, 'silent_devices') !== null || readNum(kpi, 'never_devices') !== null);
      if (hasHubCounts) {
        counts.online = readNum(kpi, 'online_devices');
        counts.slow = readNum(kpi, 'slow_devices') ?? counts.slow;
        counts.silent = readNum(kpi, 'silent_devices') ?? counts.silent;
        counts.never = readNum(kpi, 'never_devices') ?? counts.never;
        counts.total = readNum(kpi, 'total_devices');
      }
    }
    counts.quiet = counts.silent + counts.never;
    return counts;
  }

  function isTaskQuietOrStuck(t) {
    if (!t || typeof t !== 'object') return false;
    if (isHumanAssignedTask(t)) return false;
    if (typeof t.maybe_stuck === 'boolean') return t.maybe_stuck;
    if (t.device_silent === true) return true;
    if (!ACTIVE_TASK_STATUS_SET.has(String(t.status || '').trim().toLowerCase())) return false;
    const dp = String(t.device_presence || '').trim().toLowerCase();
    return dp === 'silent' || dp === 'never';
  }

  function taskStuckReasonKo(t) {
    if (!t || typeof t !== 'object') return '';
    if (isHumanAssignedTask(t)) return '';
    const explicit = String(t.stuck_reason || '').trim();
    if (explicit) return explicit;
    const dp = String(t.device_presence || '').trim().toLowerCase();
    if (dp === 'never') return '아직 신호 없음';
    if (t.device_silent_minutes !== null && t.device_silent_minutes !== undefined && t.device_silent_minutes !== '' && Number.isFinite(Number(t.device_silent_minutes))) {
      const el = formatElapsedKo(Math.max(0, Math.floor(Number(t.device_silent_minutes))), 'minutes');
      return el === '방금' ? '방금 신호 없음' : `${el}째 신호 없음`;
    }
    return '신호 없음';
  }

  function taskNoProgressReasonKo(t) {
    if (!t || typeof t !== 'object') return '';
    if (isHumanAssignedTask(t)) return '';
    if (t.no_progress !== true) return '';
    const explicit = String(t.no_progress_reason || '').trim();
    if (explicit) return explicit;
    if (t.no_progress_minutes !== null && t.no_progress_minutes !== undefined && t.no_progress_minutes !== '' && Number.isFinite(Number(t.no_progress_minutes))) {
      const el = formatElapsedKo(Math.max(0, Math.floor(Number(t.no_progress_minutes))), 'minutes');
      return el === '방금' ? '방금 소식 없음' : `${el}째 소식 없음`;
    }
    return '소식 없음';
  }

  function resolveStuckTasks(tasks, overview = null) {
    if (overview && Array.isArray(overview.stuck_tasks)) return overview.stuck_tasks;
    return (Array.isArray(tasks) ? tasks : []).filter(t => isTaskQuietOrStuck(t));
  }

  function resolveMilestoneHealth(m) {
    const src = m && typeof m === 'object' ? m : {};
    const rawHealth = String(src.health || '').trim().toLowerCase();
    const st = String(src.status || '').trim().toLowerCase();
    const hasHubHealth = VALID_MILESTONE_HEALTHS.has(rawHealth);
    const health = hasHubHealth
      ? rawHealth
      : (st === 'done' ? 'done' : st === 'at_risk' ? 'at_risk' : (!src.due_at ? 'no_date' : 'on_track'));
    const reasons = Array.isArray(src.health_reasons)
      ? src.health_reasons.map(r => String(r || '').trim()).filter(Boolean)
      : [];
    const daysLeft = (src.days_left !== null && src.days_left !== undefined && src.days_left !== '' && Number.isFinite(Number(src.days_left)))
      ? Number(src.days_left)
      : null;
    const daysOverdue = (src.days_overdue !== null && src.days_overdue !== undefined && src.days_overdue !== '' && Number.isFinite(Number(src.days_overdue)))
      ? Number(src.days_overdue)
      : null;
    return { health, reasons, daysLeft, daysOverdue, hasHubHealth };
  }

  function fmtKoreanMonthDay(raw) {
    if (raw === null || raw === undefined || raw === '') return '';
    const n = Number(raw);
    const d = (Number.isFinite(n) && n > 0) ? new Date(n) : new Date(String(raw));
    if (Number.isNaN(d.getTime())) return '';
    return `${d.getMonth() + 1}월 ${d.getDate()}일`;
  }

  function fmtMilestoneDueChangeLabel(m) {
    const list = Array.isArray(m && m.due_changes) ? m.due_changes : [];
    if (!list.length) return '';
    const first = list[0] || {};
    const last = list[list.length - 1] || {};
    const fromRaw = first.old_value ?? (m && m.first_due_at) ?? null;
    const toRaw = last.new_value ?? (m && m.due_at) ?? null;
    const fromLbl = fromRaw !== null && fromRaw !== undefined && fromRaw !== '' ? fmtKoreanMonthDay(fromRaw) : '미정';
    const toLbl = toRaw !== null && toRaw !== undefined && toRaw !== '' ? fmtKoreanMonthDay(toRaw) : '미정';
    if (!fromLbl || !toLbl) return '';
    const particle = toLbl === '미정' ? '으로' : '로';
    const countSuffix = list.length >= 2 ? ` (${list.length}회)` : '';
    return `마감이 ${fromLbl}에서 ${toLbl}${particle} 바뀜${countSuffix}`;
  }

  function fmtMilestoneHealthDelta(m) {
    const h = resolveMilestoneHealth(m);
    if (h.health === 'done') return '';
    if (h.health === 'late') {
      return (h.daysOverdue !== null && h.daysOverdue > 0) ? `D+${h.daysOverdue}` : '지연';
    }
    if (h.daysLeft !== null) {
      if (h.daysLeft > 0) return `D-${h.daysLeft}`;
      if (h.daysLeft === 0) return 'D-0';
      return `D+${Math.abs(h.daysLeft)}`;
    }
    if (h.health === 'no_date') return '';
    if (m && m.due_at) {
      const dDays = Math.ceil((Number(m.due_at) - Date.now()) / 86400000);
      return dDays >= 0 ? `D-${dDays}` : `D+${Math.abs(dDays)}`;
    }
    return '';
  }

  function milestoneHealthBadge(m) {
    const h = resolveMilestoneHealth(m);
    if (!h.hasHubHealth && typeof statusBadge === 'function') {
      return statusBadge(m?.status);
    }
    const meta = {
      done: ['ok', '완료'],
      late: ['danger', '지연'],
      at_risk: ['warn', '위험'],
      no_date: ['', '마감 미정'],
      on_track: ['ok', '정상']
    }[h.health] || ['', h.health || '-'];
    const tip = h.reasons.length ? ` title="${esc(h.reasons.join(' · '))}"` : '';
    return `<span class="badge ${meta[0]}"${tip}>${esc(meta[1])}</span>`;
  }

  function pickNearestIncompleteMilestone(msList) {
    const incomplete = (Array.isArray(msList) ? msList : []).filter(m => {
      if (!m) return false;
      const st = String(m.status || '').trim().toLowerCase();
      if (st === 'done' || st === 'cancelled') return false;
      return resolveMilestoneHealth(m).health !== 'done';
    });
    if (!incomplete.length) return null;
    incomplete.sort((a, b) => {
      const aHas = a.due_at !== null && a.due_at !== undefined && a.due_at !== '' && Number.isFinite(Number(a.due_at)) && Number(a.due_at) > 0;
      const bHas = b.due_at !== null && b.due_at !== undefined && b.due_at !== '' && Number.isFinite(Number(b.due_at)) && Number(b.due_at) > 0;
      if (aHas !== bHas) return aHas ? -1 : 1;
      if (aHas && bHas) return Number(a.due_at) - Number(b.due_at);
      return Number(a.sort_order ?? 10) - Number(b.sort_order ?? 10);
    });
    return incomplete[0];
  }

  function taskStatusKo(st) {
    const map = {
      queued: '대기', requeued: '재대기', assigned: '배정됨', dispatched: '전달됨', accepted: '수락됨',
      running: '실행 중', verifying: '검증 중', verified: '검증 완료', blocked: '차단됨', failed: '실패',
      done: '완료', human_closed: '사람이 마감', cancelled: '취소됨', active: '진행 중', paused: '일시중지', at_risk: '위험'
    };
    return map[String(st || '').trim()] || String(st || '-');
  }

  function formatTaskAuditEntry(a) {
    const d = (a.detail && typeof a.detail === 'object' && !Array.isArray(a.detail)) ? a.detail : (parseJsonSafe(a.detail, {}) || {});
    const actor = esc(resolvePeerDisplayName(a.actor || '시스템'));
    const closeReason = String(d.close_reason || a.close_reason || '').trim();
    const reasonHtml = closeReason ? `<span class="tl-close-reason">사유: ${esc(closeReason)}</span>` : '';
    switch (a.event) {
      case 'created': return `${actor}님이 과제를 생성했습니다 <span class="uxi-tl-kind">상태: ${esc(taskStatusKo(d.status || 'queued'))}</span>`;
      case 'transition': return `${actor}님이 상태를 ${esc(taskStatusKo(d.from || '-'))} → ${esc(taskStatusKo(d.to || '-'))}(으)로 변경했습니다${reasonHtml}`;
      case 'assigned':
      case 'assignment': {
        const isHumanEvt = String(d.assignee_kind || '').toLowerCase() === 'human' || Boolean(d.assignee_person_id);
        const targetTxt = isHumanEvt
          ? `사람 · ${lookupPersonDisplayName(d.assignee_person_id || d.assignee || '')}`
          : resolvePeerDisplayName(d.assignee_id || d.to || d.assignee || '-');
        return `${actor}님이 담당을 ${esc(targetTxt)}(으)로 배정했습니다`;
      }
      case 'evidence_verified': return `${actor}님이 증거를 검증했습니다 · 판정 ${esc(d.decision || '-')} · PR #${esc(d.pr_number || '-')}`;
      case 'rework_requested': return `${actor}님이 재작업을 요청했습니다 (${esc(d.reworks ?? '?')}회) — ${esc(d.reason || '')}`;
      case 'dependency_wait': return `${actor} · 선행 과제 ${esc(d.waiting_for || '-')} 완료를 기다리는 중입니다`;
      case 'area_violation_detected': return `${actor} · 영역 경계 위반 감지 (PR #${esc(d.pr_number || '-')}, ${esc(d.file || '')})`;
      default: return `${actor} · ${esc(a.event || '기록')}${reasonHtml}`;
    }
  }

  function commentDeliveryStatusLabel(raw) {
    const st = String(raw || '').trim().toLowerCase();
    if (st === 'pending') return '전달 기다림';
    if (st === 'delivered') return '전달됨';
    if (st === 'read') return '읽음';
    return '';
  }

  function renderCommentDeliveryStatus(raw) {
    const lbl = commentDeliveryStatusLabel(raw);
    if (!lbl) return '';
    const st = String(raw || '').trim().toLowerCase();
    return `<span class="uxi-tl-delivery is-${esc(st)}" title="전달 상태">${esc(lbl)}</span>`;
  }

  function renderTaskUnifiedTimeline(entries) {
    const list = Array.isArray(entries) ? entries : [];
    if (!list.length) return '<div class="muted" style="font-size:12px">아직 기록이 없어요. 아래에서 첫 한마디를 남겨 보세요.</div>';
    const kindMeta = {
      worklog: { label: '작업 이력', cls: 'k-worklog' },
      comment: { label: '코멘트', cls: 'k-comment' },
      blocker: { label: '차단 사유', cls: 'k-blocker' },
      decision: { label: '결정 메모', cls: 'k-decision' }
    };
    const sorted = list.slice().sort((a, b) => {
      const ta = Number(a && (a.created_at ?? a.reported_at ?? a.at) || 0);
      const tb = Number(b && (b.created_at ?? b.reported_at ?? b.at) || 0);
      return ta - tb;
    });
    return `<div class="uxi-tl-list">${sorted.reverse().map(e => {
      if (e.type === 'audit') {
        return `<div class="uxi-tl-audit"><span aria-hidden="true">•</span><span>${formatTaskAuditEntry(e)}</span><span class="uxi-tl-time">${esc(fmtTimeAgo(e.at))}</span></div>`;
      }
      if (e.type === 'evidence') {
        const pass = String(e.decision || '').toLowerCase() === 'pass' || e.valid === true;
        return `<div class="uxi-tl-ev"><span class="uxi-ev-badge ${pass ? 'ok' : 'warn'}">${pass ? '✓ PASS' : '↻ REWORK'}</span><span class="uxi-ev-model">${esc(e.producer_model || e.reporter_peer_id || '검증 에이전트')}</span><span class="mono uxi-ev-fork">${esc(e.fork_id || '')}</span><span class="uxi-tl-time">${esc(fmtTimeAgo(e.reported_at || e.at))}</span></div>`;
      }
      const km = kindMeta[e.entry_kind || e.type] || kindMeta.comment;
      const evidenceRaw = String(e.evidence_ref || '');
      const evidenceSafeUrl = safeHttpUrl(evidenceRaw);
      const evidenceLooksHttp = /^https?:\/\//i.test(evidenceRaw.trim());
      const evidenceHasScheme = /^[a-z][a-z0-9+.-]*:/i.test(evidenceRaw.trim());
      const ref = evidenceRaw ? (evidenceLooksHttp
        ? (evidenceSafeUrl
          ? `<a class="uxi-tl-ref" href="${esc(evidenceSafeUrl)}" target="_blank" rel="noopener noreferrer" title="참조 열기">${icoSvg('link')} ${esc(truncText(evidenceRaw, 40))}</a>`
          : `<span class="uxi-tl-ref" title="안전하지 않은 외부 참조는 비활성화됨">${icoSvg('link')} ${esc(truncText(evidenceRaw, 40))}</span>`)
        : (evidenceHasScheme
          ? `<span class="uxi-tl-ref" title="외부 실행 링크는 비활성화됨">${icoSvg('link')} ${esc(truncText(evidenceRaw, 40))}</span>`
          : `<button type="button" class="uxi-tl-ref" data-uxi-tl-copy="${esc(evidenceRaw)}" title="클릭하여 참조 복사">${icoSvg('link')} ${esc(truncText(evidenceRaw, 40))}</button>`)) : '';
      const deliveryHtml = renderCommentDeliveryStatus(e.delivery_status);
      const threadTag = e._thread_title ? `<span class="uxi-tl-thread-tag" title="${esc(e._thread_title)}">논의</span>` : '';
      return `<div class="uxi-tl-item">
        <div class="uxi-tl-head">
          <span class="uxi-tl-kind ${km.cls}">${km.label}</span>
          ${threadTag}
          <span class="uxi-tl-author">${esc(resolvePeerDisplayName(e.author || '-'))}</span>
          ${deliveryHtml}
          <span class="uxi-tl-time">${esc(fmtTimeAgo(e.created_at || e.at))}</span>
        </div>
        <div class="uxi-tl-body">${esc(e.body || '')}</div>
        ${ref}
      </div>`;
    }).join('')}</div>`;
  }

  const HISTORY_PAGE_SIZE = 50;

  function parsePagedHistoryResponse(res, listKey) {
    if (Array.isArray(res)) {
      return { items: res, total: res.length, offset: 0, limit: res.length, hasMore: false };
    }
    const items = (res && Array.isArray(res[listKey])) ? res[listKey] : [];
    const hasMeta = Boolean(res && res.offset !== undefined && res.offset !== null && Number.isFinite(Number(res.offset)));
    const offset = hasMeta ? Math.max(0, Math.floor(Number(res.offset))) : 0;
    const total = (res && res.total !== undefined && res.total !== null && Number.isFinite(Number(res.total)))
      ? Math.max(offset + items.length, Math.floor(Number(res.total)))
      : (offset + items.length);
    const limit = (res && res.limit !== undefined && res.limit !== null && Number.isFinite(Number(res.limit)))
      ? Math.max(0, Math.floor(Number(res.limit)))
      : items.length;
    const hasMore = hasMeta
      ? (res.has_more !== undefined ? Boolean(res.has_more) && offset > 0 : offset > 0)
      : false;
    return { items, total, offset, limit, hasMore };
  }

  function historyItemKey(item, kind) {
    if (!item || typeof item !== 'object') return `p:${String(item)}`;
    if (kind === 'audit' || item.type === 'audit') {
      if (item.seq !== undefined && item.seq !== null) return `audit:${item.seq}`;
      if (item.id !== undefined && item.id !== null) return `audit-id:${item.id}`;
      return `audit-raw:${item.at ?? ''}:${item.actor || ''}:${item.event || ''}:${JSON.stringify(item.detail ?? null)}`;
    }
    if (item.type === 'evidence') {
      if (item.evidence_id !== undefined && item.evidence_id !== null) return `ev:${item.evidence_id}`;
      if (item.id !== undefined && item.id !== null) return `ev-id:${item.id}`;
      return `ev-raw:${item.reported_at ?? item.at ?? ''}:${item.fork_id || ''}:${item.decision || ''}`;
    }
    if (item.comment_id !== undefined && item.comment_id !== null) return `cmt:${item.comment_id}`;
    if (item.id !== undefined && item.id !== null) return `id:${item.type || ''}:${item.id}`;
    return `raw:${item.type || ''}:${item.created_at ?? item.at ?? ''}:${item.author || ''}:${item.body || ''}`;
  }

  function prependUniqueHistory(older, existing, kind) {
    const seen = new Set();
    const out = [];
    const oldList = Array.isArray(older) ? older : [];
    const curList = Array.isArray(existing) ? existing : [];
    for (const item of oldList.concat(curList)) {
      const k = historyItemKey(item, kind);
      if (seen.has(k)) continue;
      seen.add(k);
      out.push(item);
    }
    return out;
  }

  function calcPrevHistoryPage(currentOffset, pageSize = HISTORY_PAGE_SIZE) {
    const cur = Math.max(0, Math.floor(Number(currentOffset) || 0));
    const size = Math.max(1, Math.floor(Number(pageSize) || HISTORY_PAGE_SIZE));
    const prevLimit = Math.min(size, cur);
    const prevOffset = Math.max(0, cur - prevLimit);
    return { prevOffset, prevLimit };
  }

  function buildHistoryMoreBarHtml({ offset, loading, errMsg, barId }) {
    const rem = Math.max(0, Math.floor(Number(offset) || 0));
    const errText = String(errMsg || '');
    if (rem <= 0 && !errText) return '';
    const label = loading ? '불러오는 중…' : '이전 기록 더 보기';
    const aria = loading ? '이전 기록 불러오는 중' : `이전 기록 더 보기 (${rem}건 남음)`;
    return `<div class="uxi-history-more-bar"${barId ? ` id="${esc(barId)}"` : ''}>${rem > 0 ? `<button type="button" class="uxi-history-more-btn" data-history-more="1" aria-label="${esc(aria)}"${loading ? ' disabled aria-busy="true"' : ''}><span>${esc(label)}</span>${loading ? '' : `<span class="uxi-history-more-cnt">${rem}건 남음</span>`}</button>` : ''}<span class="uxi-history-more-err" role="alert"${errText ? '' : ' hidden'}>${esc(errText)}</span></div>`;
  }

  function clipCardText(str, maxChars) {
    const clean = String(str || '').replace(/\s+/g, ' ').trim();
    if (!clean) return '';
    const chars = Array.from(clean);
    return chars.length > maxChars ? `${chars.slice(0, maxChars).join('')}…` : clean;
  }

  function parseProjectDescription(description) {
    const src = String(description || '').replace(/\r/g, '');
    const tagRe = /\[(개요|작품|신청 ID|배포|상태|팀원|계정|아이디어)\]\s*/g;
    const found = [];
    let m;
    while ((m = tagRe.exec(src)) !== null) found.push({ key: m[1], start: tagRe.lastIndex, tagStart: m.index });
    const rows = found.map((f, i) => {
      const end = i + 1 < found.length ? found[i + 1].tagStart : src.length;
      return { key: f.key, value: src.slice(f.start, end).replace(/\s+/g, ' ').trim() };
    }).filter(r => r.value);
    const plain = found.length ? src.slice(0, found[0].tagStart).trim() : src.trim();
    return { rows, plain };
  }

  function projectOperationalStatus(p, taggedStatus = '') {
    const raw = `${taggedStatus || ''} ${p && p.status || ''}`.toLowerCase();
    const archived = /보관|완료|archiv|done|closed/.test(raw);
    return archived
      ? { label: '보관·완료', cls: '', active: false }
      : { label: '운영 중', cls: 'ok', active: true };
  }

  const PF_LIVE_WINDOW_MS = 10 * 60 * 1000;
  const PF_MAX_CLOCK_SKEW_MS = 2 * 60 * 1000;

  function parseKoTimestamp(value) {
    if (value === null || value === undefined || value === '' || typeof value === 'boolean') return null;
    if (typeof value === 'number') {
      if (!Number.isFinite(value) || value <= 0) return null;
      return value < 1e12 ? value * 1000 : value;
    }
    if (typeof value === 'string') {
      const trimmed = value.trim();
      if (!trimmed) return null;
      if (/^\d+$/.test(trimmed)) {
        const n = Number(trimmed);
        if (!Number.isFinite(n) || n <= 0) return null;
        return n < 1e12 ? n * 1000 : n;
      }
      const parsed = Date.parse(trimmed);
      return Number.isNaN(parsed) ? null : parsed;
    }
    return null;
  }

  function formatExactDateTimeKo(value) {
    const ms = parseKoTimestamp(value);
    if (ms === null) return '';
    const d = new Date(ms);
    if (Number.isNaN(d.getTime())) return '';
    const y = d.getFullYear();
    const m = String(d.getMonth() + 1).padStart(2, '0');
    const day = String(d.getDate()).padStart(2, '0');
    const hh = String(d.getHours()).padStart(2, '0');
    const mm = String(d.getMinutes()).padStart(2, '0');
    return `${y}-${m}-${day} ${hh}:${mm}`;
  }

  function formatDueKo(ts, nowMs = Date.now()) {
    const dueMs = parseKoTimestamp(ts);
    if (dueMs === null) return '';
    const d = new Date(dueMs);
    const n = new Date(Number.isFinite(Number(nowMs)) ? Number(nowMs) : Date.now());
    if (Number.isNaN(d.getTime()) || Number.isNaN(n.getTime())) return '';
    const dueDay = Math.round(Date.UTC(d.getFullYear(), d.getMonth(), d.getDate()) / 86400000);
    const nowDay = Math.round(Date.UTC(n.getFullYear(), n.getMonth(), n.getDate()) / 86400000);
    const diff = dueDay - nowDay;
    if (diff === 0) return '오늘';
    if (diff === 1) return '내일';
    if (diff >= 2 && diff <= 7) return `${diff}일 남음`;
    if (diff > 7) return `${d.getMonth() + 1}월 ${d.getDate()}일`;
    if (diff === -1) return '어제 마감';
    return `${Math.abs(diff)}일 지남`;
  }

  function formatElapsedKo(msOrMinutes, opts = null) {
    if (msOrMinutes === null || msOrMinutes === undefined || msOrMinutes === '' || typeof msOrMinutes === 'boolean') return '';
    const explicitUnit = (opts === 'min' || opts === 'minutes' || (opts && opts.unit === 'minutes'))
      ? 'minutes'
      : ((opts === 'ms' || (opts && opts.unit === 'ms')) ? 'ms' : '');
    let ms = NaN;
    if (typeof msOrMinutes === 'object') {
      if (msOrMinutes.minutes !== undefined && msOrMinutes.minutes !== null && msOrMinutes.minutes !== '') {
        ms = Number(msOrMinutes.minutes) * 60000;
      } else if (msOrMinutes.ms !== undefined && msOrMinutes.ms !== null && msOrMinutes.ms !== '') {
        ms = Number(msOrMinutes.ms);
      }
    } else {
      const n = Number(msOrMinutes);
      if (Number.isFinite(n)) {
        if (explicitUnit === 'minutes') ms = n * 60000;
        else if (explicitUnit === 'ms') ms = n;
        else ms = n >= 10000 ? n : n * 60000;
      }
    }
    if (!Number.isFinite(ms)) return '';
    const clamped = Math.max(0, ms);
    const mins = Math.floor(clamped / 60000);
    if (mins < 1) return '방금';
    if (mins < 60) return `${mins}분`;
    const hrs = Math.floor(mins / 60);
    if (hrs < 24) return `${hrs}시간`;
    return `${Math.floor(hrs / 24)}일`;
  }

  function fmtLiveAgeKo(tsMs, nowMs = Date.now()) {
    const n = Number(tsMs || 0);
    if (!Number.isFinite(n) || n <= 0 || n > nowMs + PF_MAX_CLOCK_SKEW_MS) return '활동 기록 없음';
    const el = formatElapsedKo(Math.max(0, nowMs - n), 'ms');
    return el === '방금' ? '방금' : `${el} 전`;
  }

  function isFreshLivenessTs(tsMs, nowMs = Date.now()) {
    const n = Number(tsMs || 0);
    return Number.isFinite(n) && n > 0 && n <= nowMs + PF_MAX_CLOCK_SKEW_MS && (nowMs - n) <= PF_LIVE_WINDOW_MS;
  }

  function taskLatestSignalMs(t, nowMs = Date.now()) {
    if (!t) return 0;
    const cap = nowMs + PF_MAX_CLOCK_SKEW_MS;
    const hb = Number(t.last_heartbeat || 0);
    const upd = Number(t.updated_at || 0);
    const vHb = Number.isFinite(hb) && hb > 0 && hb <= cap ? hb : 0;
    const vUpd = Number.isFinite(upd) && upd > 0 && upd <= cap ? upd : 0;
    return Math.max(vHb, vUpd);
  }

  function isTaskLiveWorking(t, nowMs = Date.now()) {
    if (!t || (t.status !== 'running' && t.status !== 'verifying')) return false;
    if (isTaskQuietOrStuck(t)) return false;
    const lease = Number(t.lease_until || 0);
    if (Number.isFinite(lease) && lease > nowMs) return true;
    return isFreshLivenessTs(taskLatestSignalMs(t, nowMs), nowMs);
  }

  function getProjectLiveActivity(p) {
    const nowMs = Date.now();
    const s = (p && p.summary) || {};
    const tasksScoped = Boolean(state.milestoneId || (state.projectId && state.projectId !== p.project_id));
    const pTasks = tasksScoped ? [] : (state.tasks || []).filter(t => t && t.project_id === p.project_id);
    const useSummary = tasksScoped || (pTasks.length === 0 && Number(s.task_total || 0) > 0);
    const hasBlocked = (s.task_blocked || 0) > 0;
    const hasDrift = (s.drift_count || 0) > 0;
    const hasInbox = (s.inbox_count || 0) > 0;
    const { done, total } = readHubProgress(s, { doneKey: 'task_done', totalKey: 'task_total' });

    let liveRunCnt = 0, liveVerCnt = 0, staleCnt = 0, quietDevCnt = 0, assignedCnt = 0, queuedCnt = 0;
    let latestTs = 0, liveLease = 0, sampleRun = '', sampleVer = '', sampleStale = '', sampleAssigned = '', nextQueue = '';

    if (useSummary) {
      const sumLastAt = Number(s.last_active_at || 0);
      const sumLease = Number(s.live_lease_until || 0);
      const sumHasActiveLease = Number.isFinite(sumLease) && sumLease > nowMs;
      const sumSignalFresh = isFreshLivenessTs(sumLastAt, nowMs);
      const sumStillLive = sumHasActiveLease || sumSignalFresh;
      const rawLiveRun = Number(s.task_live_running || 0);
      const rawLiveVer = Number(s.task_live_verifying || 0);
      const rawStale = Number(s.task_stale_active || 0);
      liveRunCnt = sumStillLive ? rawLiveRun : 0;
      liveVerCnt = sumStillLive ? rawLiveVer : 0;
      staleCnt = rawStale + (sumStillLive ? 0 : (rawLiveRun + rawLiveVer));
      quietDevCnt = Number(s.task_quiet_device || 0);
      assignedCnt = Number(s.task_assigned_waiting || 0);
      queuedCnt = Number(s.task_queued || 0);
      latestTs = sumLastAt;
      liveLease = sumHasActiveLease ? sumLease : 0;
    } else {
      const runningTasks = pTasks.filter(t => t.status === 'running');
      const verifyingTasks = pTasks.filter(t => t.status === 'verifying');
      const quietTasks = pTasks.filter(t => isTaskQuietOrStuck(t));
      const liveRunning = runningTasks.filter(t => isTaskLiveWorking(t, nowMs));
      const liveVerifying = verifyingTasks.filter(t => isTaskLiveWorking(t, nowMs));
      const staleActive = [...runningTasks, ...verifyingTasks].filter(t => !isTaskLiveWorking(t, nowMs) && !isTaskQuietOrStuck(t));
      const assignedTasks = pTasks.filter(t => t.status === 'dispatched' || t.status === 'accepted');
      const queuedTasks = pTasks.filter(t => t.status === 'queued');
      liveRunCnt = liveRunning.length;
      liveVerCnt = liveVerifying.length;
      staleCnt = staleActive.length;
      quietDevCnt = quietTasks.length;
      assignedCnt = assignedTasks.length;
      queuedCnt = queuedTasks.length;
      if (liveRunning.length) {
        latestTs = Math.max(...liveRunning.map(t => taskLatestSignalMs(t, nowMs)));
        liveLease = Math.max(0, ...liveRunning.map(t => Number(t.lease_until || 0)));
        sampleRun = liveRunning.slice(0, 2).map(t => t.title).filter(Boolean).join(', ');
      } else if (liveVerifying.length) {
        latestTs = Math.max(...liveVerifying.map(t => taskLatestSignalMs(t, nowMs)));
        liveLease = Math.max(0, ...liveVerifying.map(t => Number(t.lease_until || 0)));
        sampleVer = liveVerifying.slice(0, 2).map(t => t.title).filter(Boolean).join(', ');
      } else if (staleActive.length) {
        latestTs = Math.max(...staleActive.map(t => taskLatestSignalMs(t, nowMs)));
        sampleStale = staleActive.slice(0, 2).map(t => t.title).filter(Boolean).join(', ');
      }
      sampleAssigned = assignedTasks.slice(0, 2).map(t => t.title).filter(Boolean).join(', ');
      nextQueue = queuedTasks[0] && queuedTasks[0].title ? ` · 다음: ${queuedTasks[0].title}` : '';
    }

    if (liveRunCnt > 0) {
      const recency = liveLease > nowMs && !isFreshLivenessTs(latestTs, nowMs)
        ? '실행 리스 활성'
        : `최근 활동 ${fmtLiveAgeKo(latestTs, nowMs)}`;
      return {
        spinning: true,
        kind: 'running',
        pillCls: 'is-running',
        dotCls: 'ok',
        label: hasBlocked ? '병목·작업 중' : '작업 중',
        title: `실제 작업 중 ${liveRunCnt}건 (${recency})${sampleRun ? ` · ${sampleRun}` : ''}${queuedCnt ? ` · 대기 ${queuedCnt}건` : ''}`,
      };
    }
    if (liveVerCnt > 0) {
      const recency = liveLease > nowMs && !isFreshLivenessTs(latestTs, nowMs)
        ? '검증 리스 활성'
        : `최근 활동 ${fmtLiveAgeKo(latestTs, nowMs)}`;
      return {
        spinning: true,
        kind: 'verifying',
        pillCls: 'is-verifying',
        dotCls: 'ok',
        label: '검증 중',
        title: `실제 검증 중 ${liveVerCnt}건 (${recency})${sampleVer ? ` · ${sampleVer}` : ''}`,
      };
    }
    if (quietDevCnt > 0) {
      return {
        spinning: false,
        kind: 'stuck',
        pillCls: 'is-stale',
        dotCls: 'warn',
        label: hasBlocked ? '병목·신호 없음' : '신호 없음',
        title: `담당 장치 신호 없음으로 멈춘 것 같은 과제 ${quietDevCnt}건`,
      };
    }
    if (staleCnt > 0) {
      return {
        spinning: false,
        kind: 'stale',
        pillCls: 'is-stale',
        dotCls: 'stale',
        label: hasBlocked ? '병목·유휴' : '진행·유휴',
        title: `상태는 실행 중(${staleCnt}건)이나 최근 10분 내 활동 없음 (마지막 활동 ${fmtLiveAgeKo(latestTs, nowMs)})${sampleStale ? ` · ${sampleStale}` : ''}`,
      };
    }
    if (assignedCnt > 0) {
      return {
        spinning: false,
        kind: 'assigned',
        pillCls: 'is-review',
        dotCls: 'warn',
        label: '배정 대기',
        title: `배정됨(실행 대기) ${assignedCnt}건${sampleAssigned ? `: ${sampleAssigned}` : ''}`,
      };
    }
    if (hasBlocked || hasDrift) {
      return {
        spinning: false,
        kind: 'blocked',
        pillCls: 'is-blocked',
        dotCls: 'danger',
        label: '병목·대기',
        title: `실행 중 없음 · 차단 ${s.task_blocked || 0}건 · 지연 ${s.drift_count || 0}건`,
      };
    }
    if (hasInbox) {
      return {
        spinning: false,
        kind: 'review',
        pillCls: 'is-review',
        dotCls: 'warn',
        label: '검토 대기',
        title: `실행 중 없음 · 확인·결정 대기 ${s.inbox_count || 0}건`,
      };
    }
    if (total > 0 && done >= total) {
      return {
        spinning: false,
        kind: 'done',
        pillCls: 'is-done',
        dotCls: 'ok',
        label: '완료',
        title: `전체 과제 완료 (${done}/${total})`,
      };
    }
    if (queuedCnt > 0) {
      return {
        spinning: false,
        kind: 'waiting',
        pillCls: 'is-waiting',
        dotCls: 'idle',
        label: '대기 중',
        title: `실행 중 없음 · 대기 ${queuedCnt}건${nextQueue}`,
      };
    }
    if (total === 0) {
      return {
        spinning: false,
        kind: 'empty',
        pillCls: 'is-waiting',
        dotCls: 'idle',
        label: p && p.status === 'archived' ? '보관' : '할일 없음',
        title: '등록된 할일 없음',
      };
    }
    return {
      spinning: false,
      kind: 'idle',
      pillCls: 'is-waiting',
      dotCls: 'idle',
      label: p && p.status === 'archived' ? '보관' : '대기 중',
      title: '실행 중인 과제 없음',
    };
  }

  function displayTaskBranch(t) {
    const br = String((t && (t.branch || t.branch_name)) || '').trim();
    if (!br) return '';
    const hasEvidence = Boolean(t && (t.pr_number || t.merge_sha || t.merged_sha));
    if (!hasEvidence && /^task\/T-[-0-9A-Za-z]+/.test(br)) return '';
    return br;
  }

  function fmtDate(ms) {
    if (!ms) return '-';
    const d = new Date(Number(ms));
    if (Number.isNaN(d.getTime())) return '-';
    const m = String(d.getMonth() + 1).padStart(2, '0');
    const day = String(d.getDate()).padStart(2, '0');
    return `${m}.${day}`;
  }

  function fmtCompactDate(ms) {
    if (!ms) return '--/--';
    const d = new Date(Number(ms));
    if (Number.isNaN(d.getTime())) return '--/--';
    const m = String(d.getMonth() + 1).padStart(2, '0');
    const day = String(d.getDate()).padStart(2, '0');
    return `${m}/${day}`;
  }

  function fmtDateRange(startMs, dueMs) {
    if (!startMs && !dueMs) return '-';
    return `${fmtCompactDate(startMs)}~${fmtCompactDate(dueMs)}`;
  }

  function fmtIsoInput(ms) {
    if (!ms) return '';
    const d = new Date(Number(ms));
    if (Number.isNaN(d.getTime())) return '';
    return d.toISOString().slice(0, 10);
  }

  function parseIsoDateMs(str, endOfDay = false) {
    if (!str) return null;
    const t = new Date(`${str}T${endOfDay ? '18:00:00' : '09:00:00'}`).getTime();
    return Number.isNaN(t) ? null : t;
  }

  function fmtTimeAgo(ms) {
    if (!ms) return '-';
    const el = formatElapsedKo(Math.max(0, Date.now() - Number(ms)), 'ms');
    if (!el) return '-';
    return el === '방금' ? '방금' : `${el} 전`;
  }

  function markInitialDataLoaded(nowMs = Date.now()) {
    state.initialDataLoaded = true;
    state.lastApiSuccessAt = Number.isFinite(Number(nowMs)) && Number(nowMs) > 0 ? Number(nowMs) : Date.now();
    state.lastApiError = null;
    if (state._skelSlowTimer) {
      clearTimeout(state._skelSlowTimer);
      state._skelSlowTimer = null;
    }
  }

  function renderInitialSkeletonHtml(opts = {}) {
    const label = String(opts.label || '자료를 불러오는 중');
    const cardCount = Math.max(1, Math.min(8, Number(opts.cards || 4)));
    const elapsed = Math.max(0, Date.now() - Number(state.initialLoadStartedAt || Date.now()));
    const isSlow = Boolean(opts.slow) || elapsed >= 5000;
    const hintText = '자료를 불러오는 중이에요. 연결 상태를 확인하고 있어요.';
    return `
      <div class="pt-skeleton" role="status" aria-busy="true" aria-live="polite" aria-label="${esc(label)}">
        <div class="pt-skel-card">
          <div class="pt-skel-line" style="width:42%;height:18px"></div>
          <div class="pt-skel-line" style="width:68%;height:13px"></div>
        </div>
        <div class="grid-4">
          ${Array.from({ length: cardCount }, () => `
            <div class="pt-skel-card">
              <div class="pt-skel-line" style="width:46%;height:12px"></div>
              <div class="pt-skel-line" style="width:36%;height:24px"></div>
              <div class="pt-skel-line" style="width:74%;height:11px"></div>
            </div>`).join('')}
        </div>
        <div class="pt-skel-card">
          <div class="pt-skel-line" style="width:28%;height:16px"></div>
          <div class="pt-skel-line" style="width:94%;height:14px"></div>
          <div class="pt-skel-line" style="width:86%;height:14px"></div>
          <div class="pt-skel-line" style="width:72%;height:14px"></div>
        </div>
        <p class="pt-skel-hint" data-skel-slow-hint="1"${isSlow ? '' : ' hidden'}>${esc(hintText)}</p>
      </div>`;
  }

  function scheduleSkeletonSlowHint(containerEl) {
    if (state._skelSlowTimer) {
      clearTimeout(state._skelSlowTimer);
      state._skelSlowTimer = null;
    }
    if (state.initialDataLoaded || !containerEl) return;
    const startedAt = Number(state.initialLoadStartedAt || Date.now());
    const remaining = Math.max(0, 5000 - (Date.now() - startedAt));
    const reveal = () => {
      if (state.initialDataLoaded) return;
      const hint = containerEl.querySelector ? containerEl.querySelector('[data-skel-slow-hint="1"]') : null;
      if (hint) hint.hidden = false;
    };
    if (remaining === 0) {
      reveal();
      return;
    }
    state._skelSlowTimer = setTimeout(() => {
      state._skelSlowTimer = null;
      reveal();
    }, remaining);
  }

  function eulReulKo(word) {
    const s = String(word || '').trim();
    if (!s) return '을';
    const last = s.charCodeAt(s.length - 1);
    if (last >= 0xAC00 && last <= 0xD7A3) {
      return ((last - 0xAC00) % 28 === 0) ? '를' : '을';
    }
    return '을';
  }

  function _isCleanKoreanErrorMsg(raw) {
    if (!raw || raw.length > 90) return false;
    if (!/[가-힣]/.test(raw)) return false;
    if (/\bHTTP\s*\d{3}\b|:\d{2,5}\b|localhost|127\.0\.0\.1|failed to fetch|networkerror|econnrefused|syntaxerror|typeerror|referenceerror|abort(?:error)?|timeout|timed\s*out|\b[A-Z]{2,5}-[0-9A-Z]{8,}\b/i.test(raw)) {
      return false;
    }
    return true;
  }

  function humanErrorKo(err) {
    const raw = (typeof err === 'string'
      ? err
      : (err && typeof err.message === 'string' ? err.message : (err && typeof err.error === 'string' ? err.error : ''))).trim();
    const rawStatus = (err && typeof err === 'object' && err.status !== undefined && err.status !== null && err.status !== '')
      ? Number(err.status)
      : NaN;
    const inferredMatch = !Number.isFinite(rawStatus) ? /\bHTTP\s*(\d{3})\b|\b(400|401|403|404|409|413|429|500|502|503|504)\b/i.exec(raw) : null;
    const status = Number.isFinite(rawStatus) ? rawStatus : (inferredMatch ? Number(inferredMatch[1] || inferredMatch[2]) : NaN);
    const errName = (err && typeof err === 'object' && typeof err.name === 'string') ? err.name : '';

    if (typeof navigator !== 'undefined' && navigator.onLine === false && !Number.isFinite(status)) {
      return '인터넷이 끊겼어요. 연결을 확인한 뒤 다시 시도해 주세요.';
    }
    if (errName === 'AbortError' || /timeout|timed\s*out|시간\s*초과|abort/i.test(raw)) {
      return '응답이 너무 늦어졌어요. 잠시 뒤 다시 시도해 주세요.';
    }
    if (/failed to fetch|networkerror|load failed|econnrefused|err_connection|err_network/i.test(raw)) {
      return '허브에 연결하지 못했어요. 인터넷이나 허브 상태를 확인한 뒤 다시 시도해 주세요.';
    }

    switch (status) {
      case 400:
        return _isCleanKoreanErrorMsg(raw) ? raw : '입력 내용을 확인한 뒤 다시 시도해 주세요.';
      case 401:
        return '로그인이 만료됐어요. 다시 로그인해 주세요.';
      case 403:
        return '이 작업을 할 권한이 없어요. 관리자에게 확인해 주세요.';
      case 404:
        return '찾으시는 항목이 없어요. 목록을 새로고침해 확인해 주세요.';
      case 409:
        return '그사이 다른 곳에서 바뀌었어요. 새로고침한 뒤 다시 시도해 주세요.';
      case 413:
        return '보낼 내용이 너무 커요. 크기를 줄인 뒤 다시 시도해 주세요.';
      case 429:
        return '요청이 많았어요. 잠시 뒤 다시 시도해 주세요.';
      case 502:
      case 503:
      case 504:
        return '허브가 잠시 응답하지 않아요. 잠시 뒤 다시 시도해 주세요.';
      case 500:
        return '허브에서 문제가 생겼어요. 잠시 뒤 다시 시도해 주세요.';
      default:
        break;
    }
    if (Number.isFinite(status) && status >= 500 && status < 600) {
      return '허브에서 문제가 생겼어요. 잠시 뒤 다시 시도해 주세요.';
    }
    if (Number.isFinite(status) && status >= 400 && status < 500) {
      return _isCleanKoreanErrorMsg(raw) ? raw : '요청을 처리하지 못했어요. 입력 내용을 확인한 뒤 다시 시도해 주세요.';
    }
    if (_isCleanKoreanErrorMsg(raw)) {
      return raw;
    }
    return '처리하지 못했어요. 잠시 뒤 다시 시도해 주세요.';
  }

  function describeHubDisconnectKo(err, opts = {}) {
    const rawDetail = (typeof err === 'string'
      ? err
      : (err && typeof err.message === 'string' ? err.message : String(err || ''))).trim();
    const statusNum = (err && typeof err === 'object' && err.status !== undefined && err.status !== null && err.status !== '')
      ? Number(err.status)
      : NaN;
    const isOffline = typeof navigator !== 'undefined' && navigator.onLine === false;
    const is5xx = (Number.isFinite(statusNum) && statusNum >= 500 && statusNum < 600)
      || /\bHTTP\s*5\d{2}\b|\b50[0-9]\b|\b5[1-9]\d\b/i.test(rawDetail);
    let headline = '허브 컴퓨터가 응답하지 않아요';
    if (isOffline) headline = '인터넷이 끊겼어요';
    else if (is5xx) headline = '허브에 문제가 생겼어요';

    const nowMs = Number.isFinite(Number(opts.nowMs)) ? Number(opts.nowMs) : Date.now();
    const lastOkAt = Number(opts.lastOkAt ?? state.lastApiSuccessAt ?? 0);
    let snapshotLabel = '';
    let snapshotTitle = '';
    if (Number.isFinite(lastOkAt) && lastOkAt > 0) {
      const elapsed = formatElapsedKo(Math.max(0, nowMs - lastOkAt), 'ms');
      snapshotLabel = elapsed === '방금' ? '방금 모습' : `${elapsed} 전 모습`;
      snapshotTitle = formatExactDateTimeKo(lastOkAt);
    }
    return {
      headline,
      snapshotLabel,
      snapshotTitle,
      retryNotice: '잠시 뒤 자동으로 다시 시도해요.',
      rawDetail,
    };
  }

  function formatDisconnectBannerHtml(err, opts = {}) {
    const info = describeHubDisconnectKo(err, opts);
    const snapHtml = info.snapshotLabel
      ? ` · <span class="tabular-nums"${info.snapshotTitle ? ` title="${esc(info.snapshotTitle)}"` : ''}>${esc(info.snapshotLabel)}</span>`
      : '';
    const detailHtml = info.rawDetail
      ? `<details class="pt-disconnect-details"><summary>자세히</summary><code class="mono">${esc(info.rawDetail)}</code></details>`
      : '';
    return `<span class="pt-disconnect-msg" role="status" aria-live="polite"><span class="pt-disconnect-main"><b>${esc(info.headline)}</b>${snapHtml} · ${esc(info.retryNotice)}</span>${detailHtml}</span>`;
  }

  function fmtMin(min) {
    if (min === null || min === undefined) return '-';
    if (min < 60) return `${min}m`;
    const h = Math.floor(min / 60);
    const m = min % 60;
    return m ? `${h}h ${m}m` : `${h}h`;
  }

  function matchSearch(...fields) {
    const q = state.search.trim().toLowerCase();
    if (!q) return true;
    return fields.some(f => f !== null && f !== undefined && String(f).toLowerCase().includes(q));
  }

  function undoToastAction(entryId) {
    if (entryId == null) return null;
    return { label: '되돌리기', undoEntryId: entryId, onClick: () => runGlobalUndo(entryId) };
  }

  function toast(msg, kind = 'info', action = null, opts = null) {
    const wrap = document.getElementById('toastWrap');
    if (!wrap) return;
    while (wrap.children.length >= 4) {
      const evictCandidate = Array.from(wrap.children).find(n => !n.classList.contains('err')) || wrap.firstElementChild;
      evictCandidate?.remove();
    }
    const explicitDuration = (opts && typeof opts.durationMs === 'number')
      ? opts.durationMs
      : (action && typeof action === 'object' && typeof action.durationMs === 'number' ? action.durationMs : undefined);
    const durationMs = explicitDuration !== undefined
      ? explicitDuration
      : (kind === 'err' ? 0 : (action ? 6000 : 3200));
    const persistent = durationMs <= 0;
    const el = document.createElement('div');
    el.className = `toast ${kind}`;
    el.setAttribute('role', kind === 'err' ? 'alert' : 'status');
    if (persistent) el.dataset.persistent = '1';
    const icon = kind === 'ok' ? '✓' : kind === 'err' ? '⚠' : 'ℹ';
    el.innerHTML = `<span aria-hidden="true">${icon}</span><span class="toast-msg">${esc(msg)}</span>${action && action.label ? `<button type="button" class="toast-act"${action.undoEntryId != null ? ` data-undo-entry-id="${Number(action.undoEntryId)}"` : ''}>${esc(action.label)}</button>` : ''}<button type="button" class="toast-x" aria-label="알림 닫기">×</button>`;
    let timer = null;
    const dismiss = () => {
      if (timer) clearTimeout(timer);
      el.style.opacity = '0';
      el.style.transform = 'translateY(4px)';
      setTimeout(() => el.remove(), 150);
    };
    if (action && typeof action.onClick === 'function') {
      el.querySelector('.toast-act')?.addEventListener('click', () => {
        try { action.onClick(); } catch {}
        dismiss();
      });
    }
    el.querySelector('.toast-x')?.addEventListener('click', dismiss);
    el.addEventListener('mouseenter', () => { if (timer) { clearTimeout(timer); timer = null; } });
    el.addEventListener('mouseleave', () => {
      if (!persistent && !timer) timer = setTimeout(dismiss, 1800);
    });
    // R03-06 / R09-07: 모바일 토스트 가로 스와이프 닫기 (rAF 스로틀)
    let tStartX = 0, tStartY = 0, tDx = 0, tTracking = false, tRaf = 0;
    el.addEventListener('touchstart', ev => {
      if (!ev.touches || ev.touches.length !== 1) return;
      tStartX = ev.touches[0].clientX;
      tStartY = ev.touches[0].clientY;
      tDx = 0;
      tTracking = true;
    }, { passive: true });
    el.addEventListener('touchmove', ev => {
      if (!tTracking || !ev.touches || ev.touches.length !== 1) return;
      const dx = ev.touches[0].clientX - tStartX;
      const dy = ev.touches[0].clientY - tStartY;
      if (Math.abs(dx) > Math.abs(dy) && Math.abs(dx) > 8) {
        tDx = dx;
        if (!tRaf) {
          tRaf = requestAnimationFrame(() => {
            tRaf = 0;
            el.style.transform = `translateX(${tDx}px)`;
            el.style.opacity = String(Math.max(0.2, 1 - Math.abs(tDx) / 180));
          });
        }
      }
    }, { passive: true });
    el.addEventListener('touchend', () => {
      if (!tTracking) return;
      tTracking = false;
      if (tRaf) { cancelAnimationFrame(tRaf); tRaf = 0; }
      if (Math.abs(tDx) > 64) dismiss();
      else { el.style.transform = ''; el.style.opacity = ''; }
    }, { passive: true });
    el.addEventListener('touchcancel', () => {
      if (!tTracking) return;
      tTracking = false;
      tDx = 0;
      if (tRaf) { cancelAnimationFrame(tRaf); tRaf = 0; }
      el.style.transform = '';
      el.style.opacity = '';
    }, { passive: true });
    wrap.appendChild(el);
    if (!persistent) {
      timer = setTimeout(dismiss, durationMs);
    }
  }
