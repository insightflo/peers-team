
  // =========================================================
  // 공용 피어 색상 · 아바타 · 멘션 헬퍼 (라이트/다크 자동 대응)
  // =========================================================
  const PEER_COLORS = [
    { bg: '#5b3cc4', fg: '#ffffff', soft: '#f4f2ff', bd: '#d9d0ff' }, // KLIC violet (7.4:1)
    { bg: '#0f766e', fg: '#ffffff', soft: '#eefaf7', bd: '#b6e3d3' }, // KLIC teal (5.4:1)
    { bg: '#1d5fd6', fg: '#ffffff', soft: '#eaf0fb', bd: '#c2d6f8' }, // KLIC blue (5.8:1)
    { bg: '#92400e', fg: '#ffffff', soft: '#fef7e6', bd: '#f0d494' }, // deep amber (7.2:1)
    { bg: '#be123c', fg: '#ffffff', soft: '#fdf0f1', bd: '#f2c2c6' }, // crimson (6.5:1)
    { bg: '#3730a3', fg: '#ffffff', soft: '#edf0fc', bd: '#c7d2f7' }, // indigo (9.5:1)
    { bg: '#047857', fg: '#ffffff', soft: '#eaf7f2', bd: '#a7f3d0' }, // emerald (5.5:1)
    { bg: '#9a3412', fg: '#ffffff', soft: '#fff4ec', bd: '#fed7aa' }  // rust (7.4:1)
  ];
  const PEER_COLORS_DARK = [
    { bg: '#6d4aff', fg: '#ffffff', tx: '#c4b5fd', soft: 'rgba(109,74,255,.18)', bd: 'rgba(169,184,255,.42)' },
    { bg: '#0f766e', fg: '#ffffff', tx: '#5eead4', soft: 'rgba(20,184,166,.18)', bd: 'rgba(45,212,191,.42)' },
    { bg: '#2563eb', fg: '#ffffff', tx: '#93c5fd', soft: 'rgba(59,130,246,.18)', bd: 'rgba(145,182,255,.42)' },
    { bg: '#b45309', fg: '#ffffff', tx: '#fcd34d', soft: 'rgba(245,158,11,.18)', bd: 'rgba(241,204,135,.42)' },
    { bg: '#be123c', fg: '#ffffff', tx: '#fda4af', soft: 'rgba(244,63,94,.18)', bd: 'rgba(255,164,170,.42)' },
    { bg: '#4338ca', fg: '#ffffff', tx: '#a5b4fc', soft: 'rgba(99,102,241,.18)', bd: 'rgba(169,184,255,.42)' },
    { bg: '#047857', fg: '#ffffff', tx: '#6ee7b7', soft: 'rgba(16,185,129,.18)', bd: 'rgba(110,231,183,.42)' },
    { bg: '#9a3412', fg: '#ffffff', tx: '#fdba74', soft: 'rgba(249,115,22,.18)', bd: 'rgba(251,146,60,.42)' }
  ];

  function isDarkTheme() {
    return document.documentElement.dataset.theme === 'dark';
  }

  function peerColor(peerId) {
    const pal = isDarkTheme() ? PEER_COLORS_DARK : PEER_COLORS;
    const hubCol = isDarkTheme()
      ? { bg: '#22d3ee', soft: 'rgba(34,211,238,.16)', bd: 'rgba(34,211,238,.4)' }
      : { bg: '#0891b2', soft: '#ecfeff', bd: '#a5f3fc' };
    const humanCol = isDarkTheme()
      ? { bg: '#94a3b8', soft: 'rgba(148,163,184,.18)', bd: 'rgba(148,163,184,.38)' }
      : { bg: '#222629', soft: '#f1f5f3', bd: '#cbd6cf' };
    const key = String(peerId || 'agent').trim();
    const low = key.toLowerCase();
    if (low === 'teamd-hub') return hubCol;
    if (low === 'human' || low === '대표' || low.includes('human') || low.includes('대표') || low === 'pm') return humanCol;
    if (low === 'a1-coder' || low.includes('a1')) return pal[0];
    if (low === 'mac-coder' || low.includes('mac')) return pal[1];
    if (low === 'mac-verifier' || low.includes('verif')) return pal[2];
    if (low === 'win-coder' || low.includes('win')) return pal[3];
    let h = 0;
    for (let i = 0; i < key.length; i++) h = ((h << 5) - h + key.charCodeAt(i)) | 0;
    return pal[Math.abs(h) % pal.length];
  }

  function peerInitials(peerId) {
    const s = String(peerId || 'AG').trim();
    if (s.toLowerCase() === 'human' || s === '대표') return '대표';
    const parts = s.split(/[-_\s]+/).filter(Boolean);
    if (parts.length >= 2) return (parts[0][0] + parts[1][0]).toUpperCase();
    return s.slice(0, 2).toUpperCase();
  }

  function allPeerMembers() {
    const list = [];
    (state.devices || []).forEach(d => {
      if (isDeviceRevoked(d)) return;
      const p = resolveDevicePresence(d);
      (d.members || []).forEach(m => {
        list.push({
          ...m,
          host_id: d.host_id,
          host_name: d.display_name,
          host_status: d.status,
          host_presence: p.presence,
          host_silent_minutes: p.silentMinutes,
          host_last_seen_at: d.last_seen_at,
        });
      });
    });
    return list;
  }

  function agentAvatarHtml(peerId, size = 28, showDot = false, isOnline = true) {
    const col = peerColor(peerId);
    const ini = peerInitials(peerId);
    const fs = Math.max(9, Math.round(size * 0.36));
    const dot = showDot ? `<span class="av-dot ${isOnline ? '' : 'off'}"></span>` : '';
    return `<span class="agent-av" title="${esc(peerId)}" style="width:${size}px;height:${size}px;background:${col.bg};color:${col.fg || '#ffffff'};font-size:${fs}px">${esc(ini)}${dot}</span>`;
  }

  function highlightMentions(rawText) {
    const safe = esc(rawText || '');
    return safe.replace(/@([a-zA-Z0-9가-힣_-]+)/g, (_, tok) => {
      const low = tok.toLowerCase();
      const cls = low === 'api' ? 'area-api' : low === 'web' ? 'area-web' : low === 'infra' ? 'area-infra' : low === 'shared' ? 'area-shared' : '';
      return `<span class="mention-pill ${cls}">@${tok}</span>`;
    });
  }

  function fmtClockTime(ms) {
    if (!ms) return '';
    const d = new Date(Number(ms));
    if (Number.isNaN(d.getTime())) return '';
    const hh = String(d.getHours()).padStart(2, '0');
    const mm = String(d.getMinutes()).padStart(2, '0');
    return `${hh}:${mm}`;
  }

  // =========================================================
  // 데이터 로드 & 글로벌 상태 동기화 ([9-05] 부분 실패 복원력)
  // =========================================================
  const REFRESH_SECTION_SPECS = [
    { key: 'projects',   label: '프로젝트',    core: true  },
    { key: 'overview',   label: '홈 요약',     core: true  },
    { key: 'areas',      label: '영역·브랜치', core: true  },
    { key: 'inflight',   label: 'PR·배포',     core: true  },
    { key: 'threads',    label: '결정',        core: true  },
    { key: 'devices',    label: '팀·장치',     core: true  },
    { key: 'tasks',      label: '할일',        core: true  },
    { key: 'inbox',      label: '확인할 일',   core: true  },
    { key: 'milestones', label: '목표',        core: false },
    { key: 'flow',       label: '작업 흐름',   core: false },
    { key: 'people',     label: '참여자',      core: false }
  ];

  function buildSectionUrl(key, tzOffsetMin = -new Date().getTimezoneOffset()) {
    const pid = state.projectId;
    const mid = state.milestoneId;
    switch (key) {
      case 'projects':   return `/api/projects${qs({ include_archived: state.includeArchived ? '1' : '0' })}`;
      case 'overview':   return `/api/team/overview${qs({ project_id: pid, milestone_id: mid })}`;
      case 'areas':      return `/api/areas${qs({ project_id: pid })}`;
      case 'inflight':   return `/api/inflight${qs({ project_id: pid })}`;
      case 'threads':    return `/api/threads${qs({ project_id: pid })}`;
      case 'devices':    return `/api/devices${qs({ project_id: pid })}`;
      case 'tasks':      return `/api/tasks${qs({ project_id: pid, milestone_id: mid })}`;
      case 'inbox':      return `/api/inbox${qs({ project_id: pid })}`;
      case 'milestones': return `/api/milestones${qs({ project_id: pid })}`;
      case 'flow':       return `/api/team/flow${qs({ project_id: pid, days: 14, tz_offset_min: tzOffsetMin })}`;
      case 'people':     return `/api/people`;
      case 'wbs':        return `/api/wbs${qs({ project_id: pid })}`;
      default:           return '';
    }
  }

  function applySectionData(key, res) {
    switch (key) {
      case 'projects':
        state.projects = (res && Array.isArray(res.projects)) ? res.projects : [];
        break;
      case 'overview':
        state.overview = res || null;
        break;
      case 'flow':
        state.flow = (res && typeof res === 'object' && Array.isArray(res.days)) ? res : null;
        break;
      case 'areas':
        state.areas = (res && Array.isArray(res.areas)) ? res.areas : [];
        break;
      case 'inflight':
        state.inflight = res || null;
        break;
      case 'threads':
        state.threads = (res && Array.isArray(res.threads)) ? res.threads : [];
        break;
      case 'devices':
        state.devices = (res && Array.isArray(res.devices)) ? res.devices : [];
        state.projectParticipants = (res && Array.isArray(res.project_participants)) ? res.project_participants : [];
        break;
      case 'tasks':
        state.tasks = (res && Array.isArray(res.tasks)) ? res.tasks : [];
        break;
      case 'inbox':
        state.inbox = (res && Array.isArray(res.items)) ? res.items : [];
        break;
      case 'milestones':
        state.milestones = (res && Array.isArray(res.milestones)) ? res.milestones : [];
        break;
      case 'people':
        if (res && typeof res === 'object') {
          state.people = Array.isArray(res.people) ? res.people : [];
          state.peopleSignInEnabled = Boolean(res.sign_in_enabled);
          state.peoplePublicUrl = String(res.public_url || '');
          state.peoplePublicUrlConfigured = Boolean(res.public_url_configured);
          state.peopleIsLoopbackUrl = Boolean(res.is_loopback_url);
          state.peopleUrlWarning = String(res.warning || '');
        }
        break;
      case 'wbs':
        state.wbs = res || null;
        break;
      default:
        break;
    }
  }

  function recordSectionFailure(spec, err, nowMs = Date.now()) {
    if (err && err.status === 401 && state.auth && state.auth.auth_mode !== 'none') {
      return 'auth_expired';
    }
    // TEAM-03: /api/people 는 owner 전용 403일 수 있으므로 오류 배너로 띄우지 않음
    if (spec.key === 'people' && err && err.status === 403) {
      return 'ignored';
    }
    if (!state.failedSections || typeof state.failedSections !== 'object') state.failedSections = {};
    const lastOk = (state.sectionLastSuccessAt && state.sectionLastSuccessAt[spec.key]) || 0;
    state.failedSections[spec.key] = {
      key: spec.key,
      label: spec.label,
      core: Boolean(spec.core),
      error: err,
      message: (typeof humanErrorKo === 'function') ? humanErrorKo(err) : String(err?.message || err || ''),
      lastSuccessAt: lastOk,
      at: nowMs
    };
    return 'failed';
  }

  function clearSectionFailure(key, nowMs = Date.now()) {
    if (state.failedSections && typeof state.failedSections === 'object') {
      delete state.failedSections[key];
    }
    if (!state.sectionLastSuccessAt || typeof state.sectionLastSuccessAt !== 'object') {
      state.sectionLastSuccessAt = {};
    }
    state.sectionLastSuccessAt[key] = nowMs;
  }

  function _clearPartialBannerStyles(ob) {
    if (!ob) return;
    ob.style.background = '';
    ob.style.borderBottomColor = '';
    ob.style.color = '';
  }

  function renderPartialFailureBanner() {
    const ob = document.getElementById('offlineBanner');
    if (state._apiOffline) return;
    const failedMap = state.failedSections && typeof state.failedSections === 'object' ? state.failedSections : {};
    const entries = Object.values(failedMap);
    const dot = document.getElementById('topApiDot');
    const txt = document.getElementById('topApiTxt');
    const chip = document.getElementById('topApiChip');
    if (!entries.length) {
      if (ob) {
        ob.hidden = true;
        _clearPartialBannerStyles(ob);
      }
      if (dot) dot.className = 'dot ok';
      if (txt) txt.textContent = state.sseConnected ? 'API · SSE 실시간' : 'API 연결됨';
      if (chip) {
        chip.classList.add('is-quiet-ok');
        chip.removeAttribute('title');
      }
      return;
    }

    entries.sort((a, b) => Number(Boolean(b.core)) - Number(Boolean(a.core)));
    const shown = entries.slice(0, 3);
    const restCount = entries.length - shown.length;
    const namesTxt = restCount > 0
      ? `${shown.slice(0, 2).map(x => x.label).join(', ')} 외 ${entries.length - 2}개`
      : shown.map(x => x.label).join(', ');
    const lastLabel = restCount > 0 ? `${entries.length - 2}개` : shown[shown.length - 1].label;
    const particle = (restCount > 0 || typeof eulReulKo !== 'function') ? '를' : eulReulKo(lastLabel);
    const oldestOk = entries.reduce((min, x) => {
      const t = Number(x.lastSuccessAt || 0);
      if (t <= 0) return min;
      return min === 0 ? t : Math.min(min, t);
    }, 0);
    let elapsedTxt = '';
    if (oldestOk > 0 && typeof formatElapsedKo === 'function') {
      const el = formatElapsedKo(Math.max(0, Date.now() - oldestOk), 'ms');
      if (el) elapsedTxt = el === '방금' ? '방금 자료 표시 중' : `${el} 전 자료 표시 중`;
    }
    const firstMsg = entries[0]?.message || '';

    if (dot) dot.className = 'dot warn';
    if (txt) txt.textContent = '일부 자료 지연';
    if (chip) {
      chip.classList.remove('is-quiet-ok');
      chip.title = `${namesTxt}${particle} 못 불러왔어요`;
    }
    if (!ob) return;
    if (state._partialBannerDismissed) {
      ob.hidden = true;
      return;
    }
    ob.hidden = false;
    ob.style.background = 'var(--amber-bg)';
    ob.style.borderBottomColor = 'var(--amber-bd)';
    ob.style.color = 'var(--text)';
    ob.innerHTML = `
      <span class="pt-partial-msg" style="display:flex;align-items:center;gap:8px;flex-wrap:wrap;min-width:0">
        <span aria-hidden="true">⚠</span>
        <span><b>${esc(namesTxt)}${esc(particle)} 못 불러왔어요</b>${elapsedTxt ? ` · <span class="tabular-nums">${esc(elapsedTxt)}</span>` : ''}${firstMsg ? ` <span class="muted" style="font-size:11.5px">· ${esc(firstMsg)}</span>` : ''}</span>
      </span>
      <span style="display:flex;align-items:center;gap:6px;flex-shrink:0">
        <button class="btn xs" type="button" data-partial-retry aria-label="못 불러온 자료 다시 불러오기">다시</button>
        <button class="btn xs ghost" type="button" data-partial-dismiss aria-label="알림 닫기">×</button>
      </span>`;
    ob.querySelector('[data-partial-retry]')?.addEventListener('click', () => retryFailedSections());
    ob.querySelector('[data-partial-dismiss]')?.addEventListener('click', () => {
      state._partialBannerDismissed = true;
      ob.hidden = true;
    });
  }

  async function retryFailedSections() {
    const failedKeys = Object.keys(state.failedSections || {});
    if (!failedKeys.length) {
      await refreshAll();
      return;
    }
    state._partialBannerDismissed = false;
    const tzOffsetMin = -new Date().getTimezoneOffset();
    const nowMs = Date.now();
    const specsByKey = Object.fromEntries(REFRESH_SECTION_SPECS.map(s => [s.key, s]));
    specsByKey.wbs = { key: 'wbs', label: '목표·일정', core: true };
    const settled = await Promise.allSettled(failedKeys.map(k => api(buildSectionUrl(k, tzOffsetMin))));
    let authExpired = false;
    settled.forEach((r, idx) => {
      const key = failedKeys[idx];
      const spec = specsByKey[key] || { key, label: key, core: false };
      if (r.status === 'fulfilled') {
        applySectionData(key, r.value);
        clearSectionFailure(key, nowMs);
        if (key === 'devices' && typeof state._onDevicesUpdated === 'function') {
          try { state._onDevicesUpdated(state.devices); } catch {}
        }
      } else if (recordSectionFailure(spec, r.reason, nowMs) === 'auth_expired') {
        authExpired = true;
      }
    });
    if (authExpired) return;
    if (Object.keys(state.failedSections || {}).length === 0) {
      state._apiOffline = false;
      toast('못 불러온 자료를 모두 가져왔어요.', 'ok');
    }
    updateTopChrome();
    renderSidebarTree();
    renderMainView();
  }

  async function refreshAll() {
    const tzOffsetMin = -new Date().getTimezoneOffset();
    const nowMs = Date.now();
    const prevLastOk = state.lastApiSuccessAt;
    const prevWbsFail = (state.failedSections && state.failedSections.wbs) ? state.failedSections.wbs : null;
    const isNavigatorOffline = typeof navigator !== 'undefined' && navigator.onLine === false;

    const settled = await Promise.allSettled(
      REFRESH_SECTION_SPECS.map(spec => api(buildSectionUrl(spec.key, tzOffsetMin)))
    );

    let authExpired = false;
    let coreSuccessCount = 0;
    let firstCoreError = null;
    const nextFailed = {};
    if (prevWbsFail && state.tab === 'wbs') nextFailed.wbs = prevWbsFail;

    settled.forEach((res, idx) => {
      const spec = REFRESH_SECTION_SPECS[idx];
      if (res.status === 'fulfilled') {
        applySectionData(spec.key, res.value);
        clearSectionFailure(spec.key, nowMs);
        if (spec.core) coreSuccessCount += 1;
      } else {
        const err = res.reason;
        if (spec.core && !firstCoreError) firstCoreError = err;
        const outcome = recordSectionFailure(spec, err, nowMs);
        if (outcome === 'auth_expired') authExpired = true;
        else if (outcome === 'failed') nextFailed[spec.key] = state.failedSections[spec.key];
      }
    });

    if (authExpired) return;
    state.failedSections = nextFailed;
    state._partialBannerDismissed = false;

    // 초기 스켈레톤은 응답이 끝난 뒤 항상 해제한다 (전부 실패 시에도 이전 lastApiSuccessAt 보존)
    if (typeof markInitialDataLoaded === 'function') markInitialDataLoaded(nowMs);
    if (coreSuccessCount === 0) {
      state.lastApiSuccessAt = prevLastOk > 0 ? prevLastOk : 0;
    }

    if (coreSuccessCount === 0 || (isNavigatorOffline && coreSuccessCount < 2)) {
      setApiOffline(firstCoreError || new Error('인터넷이 끊겼어요'));
      return;
    }

    state._apiOffline = false;
    if (!state.healthSnap) fetchHealthSnap(false).catch(() => {});
    if (typeof state._onDevicesUpdated === 'function') {
      try { state._onDevicesUpdated(state.devices); } catch {}
    }

    updateTopChrome();
    renderSidebarTree();
    await loadActiveViewData({ fromRefreshAll: true });
    if (state.inspMode === 'feed') {
      renderFeedInspector();
    } else if (!state.selected && !state._pendingRef && !isMobileViewport() && state.desktopInspOpen) {
      setDesktopInspOpen(false);
    }
    renderPartialFailureBanner();
    renderMainView();
  }

  async function loadActiveViewData(opts = {}) {
    const fromRefreshAll = Boolean(opts && opts.fromRefreshAll);
    const nowMs = Date.now();
    const specsByKey = Object.fromEntries(REFRESH_SECTION_SPECS.map(s => [s.key, s]));
    specsByKey.wbs = { key: 'wbs', label: '목표·일정', core: true };

    const fetchKeys = async keys => {
      if (!keys.length) return;
      const settled = await Promise.allSettled(keys.map(k => api(buildSectionUrl(k))));
      settled.forEach((res, idx) => {
        const key = keys[idx];
        const spec = specsByKey[key] || { key, label: key, core: false };
        if (res.status === 'fulfilled') {
          applySectionData(key, res.value);
          clearSectionFailure(key, nowMs);
        } else {
          recordSectionFailure(spec, res.reason, nowMs);
        }
      });
    };

    if (state.tab === 'wbs') {
      await fetchKeys(['wbs']);
    } else if (state.tab === 'tasks' && !fromRefreshAll) {
      await fetchKeys(['tasks']);
    } else if (state.tab === 'areas' && !fromRefreshAll) {
      await fetchKeys(['areas', 'tasks']);
    } else if (state.tab === 'inflight' && !fromRefreshAll) {
      await fetchKeys(['inflight']);
    } else if (state.tab === 'threads') {
      if (!fromRefreshAll) {
        await fetchKeys(['threads', 'inbox', 'tasks']);
      }
      const targetId = state.activeThreadId && state.threads.some(x => x.thread_id === state.activeThreadId)
        ? state.activeThreadId
        : (state.threads.find(t => t.status === 'needs_human' || t.status === 'open')?.thread_id || state.threads[0]?.thread_id || '');
      if (targetId) {
        state.activeThreadId = targetId;
        await ensureThreadDetail(targetId, true);
      }
    } else if (state.tab === 'devices' && !fromRefreshAll) {
      await fetchKeys(['devices', 'tasks', 'people']);
    }
    if (!fromRefreshAll && !state._apiOffline) {
      renderPartialFailureBanner();
    }
  }

  async function ensureThreadDetail(threadId, force = false) {
    if (!threadId) return null;
    if (!force && state.threadDetails[threadId]) return state.threadDetails[threadId];
    try {
      const d = await api(`/api/threads/${encodeURIComponent(threadId)}`);
      const detail = { thread: d.thread || d, comments: d.comments || [], interactions: d.interactions || [] };
      state.threadDetails[threadId] = detail;
      const tid = detail.thread?.task_id;
      if (tid && (force || !state.taskAudits[tid])) {
        try {
          const ar = await api(`/api/tasks/${encodeURIComponent(tid)}/audit`);
          state.taskAudits[tid] = ar.audit || [];
        } catch { /* ignore */ }
      }
      return detail;
    } catch {
      return state.threadDetails[threadId] || null;
    }
  }

  function setApiOffline(errOrMsg) {
    state._apiOffline = true;
    const info = (typeof describeHubDisconnectKo === 'function')
      ? describeHubDisconnectKo(errOrMsg)
      : { headline: '허브 컴퓨터가 응답하지 않아요', rawDetail: String(errOrMsg?.message || errOrMsg || '') };
    const headline = info.headline || info.title || '허브 컴퓨터가 응답하지 않아요';
    document.getElementById('topApiChip')?.classList.remove('is-quiet-ok');
    document.getElementById('topApiDot').className = 'dot danger';
    document.getElementById('topApiTxt').textContent = headline;
    const bss = document.getElementById('bottomSseStatus');
    if (bss) bss.innerHTML = `<span class="dot danger"></span> ${esc(headline)}`;
    const mobTxt = document.getElementById('mobMoreSseTxt');
    if (mobTxt) mobTxt.textContent = headline;
    const ob = document.getElementById('offlineBanner');
    if (ob) {
      _clearPartialBannerStyles(ob);
      ob.hidden = false;
      if (typeof formatDisconnectBannerHtml === 'function') {
        ob.innerHTML = `${formatDisconnectBannerHtml(errOrMsg)}<button class="btn xs danger" id="btnRetryApi" type="button" data-offline-retry aria-label="지금 다시 연결">↻ 다시</button>`;
        ob.querySelector('#btnRetryApi, #btnRetryOffline, [data-offline-retry]')?.addEventListener('click', () => {
          connectSse();
          refreshAll();
        });
      } else {
        const ot = document.getElementById('offlineTitle');
        if (ot) ot.textContent = headline;
        const em = document.getElementById('offlineErrMsg');
        if (em) em.textContent = info.rawDetail ? `(${info.rawDetail})` : '';
      }
    }
  }

  function updateTopChrome() {
    renderPartialFailureBanner();
    const bss = document.getElementById('bottomSseStatus');
    if (bss && !state._apiOffline) bss.innerHTML = `<span class="dot ok"></span> ${state.sseConnected ? 'SSE 실시간 연결됨' : 'API 연결됨'}`;

    // 프로젝트 선택기 (새 프로젝트 · 프로젝트 관리 통합)
    const pSel = document.getElementById('globalProjectSel');
    if (pSel) {
      if (!pSel._ptProjMenuBound) {
        pSel._ptProjMenuBound = true;
        pSel.addEventListener('change', e => {
          const val = e.target.value;
          if (val === '__new_project__') {
            e.stopImmediatePropagation();
            e.preventDefault();
            e.target.value = state.projectId || '';
            if (typeof openProjectModal === 'function') openProjectModal(null);
            return;
          }
          if (val === '__edit_project__') {
            e.stopImmediatePropagation();
            e.preventDefault();
            e.target.value = state.projectId || '';
            const pid = activeProjectIdFallback();
            const proj = (state.projects || []).find(x => x.project_id === pid);
            if (proj && typeof openProjectModal === 'function') openProjectModal(proj);
          }
        }, true);
      }
      const pOpts = [`<option value="">전체 프로젝트 (${state.projects.length})</option>`]
        .concat(state.projects.map(p => `<option value="${esc(p.project_id)}">${p.status === 'archived' ? '[보관] ' : ''}${esc(p.name)}${p.repo ? ` (${esc(p.repo)})` : ''}</option>`))
        .concat([`<option value="__new_project__">+ 새 프로젝트</option>`])
        .concat(state.projectId ? [`<option value="__edit_project__">프로젝트 관리</option>`] : [])
        .concat([`<option value="__toggle_archived__">${state.includeArchived ? '보관 프로젝트 숨기기' : '보관 프로젝트 보기'}</option>`]);
      pSel.innerHTML = pOpts.join('');
      pSel.value = state.projectId;
    }

    // 마일스톤 필터 (목표)
    const mSel = document.getElementById('globalMilestoneSel');
    const msList = (state.overview && state.overview.milestones) || [];
    mSel.innerHTML = `<option value="">전체 목표</option>` +
      msList.map(m => `<option value="${esc(m.milestone_id)}">${esc(m.title || fmtHumanId(m.milestone_id, 'milestone'))}</option>`).join('');
    mSel.value = state.milestoneId;

    // v0.2.8 item 3: "확인할 일" 단일 집계 — 홈·위쪽 배지·결정 메뉴·옆 메뉴·카드·요약 창·휴대폰 알림 7자리 통일
    const unifiedHomeModel = (typeof buildCurrentHomeModel === 'function')
      ? buildCurrentHomeModel(Date.now())
      : null;
    const inboxList = unifiedHomeModel ? unifiedHomeModel.inboxItems : [];
    const alertTotal = unifiedHomeModel
      ? (unifiedHomeModel.kpiMap.inboxCount ?? inboxList.length)
      : (state.inbox || []).length;

    document.getElementById('topAlertCount').textContent = alertTotal;
    const alertChip = document.getElementById('topAlertChip');
    alertChip.className = `status-chip ${alertTotal > 0 ? 'warn' : 'is-zero-quiet'}`;

    const tThr = document.getElementById('tabThreadBadge');
    if (tThr) {
      tThr.textContent = alertTotal;
      tThr.className = `ft-badge ${alertTotal === 0 ? 'zero' : ''}`;
    }

    syncContextualTopChrome();

    // 피드 카운트
    const feedItems = buildFeedItems();
    document.getElementById('inspFeedCount').textContent = feedItems.length;

    // MOB-R01: 모바일 스마트 탑바 (뷰 제목 + 프로젝트 서브라벨), 배지, 하단 탭바 배지, 더보기 SSE 상태 동기화
    const curProj = state.projects.find(p => p.project_id === state.projectId);
    const mobViewTitle = document.getElementById('mobViewTitle');
    if (mobViewTitle) mobViewTitle.textContent = (TAB_META[state.tab] && TAB_META[state.tab].label) || state.tab;
    const mobProjTitle = document.getElementById('mobProjTitle');
    if (mobProjTitle) mobProjTitle.textContent = curProj ? curProj.name : '전체';
    const mobProjBadge = document.getElementById('mobProjBadge');
    if (mobProjBadge) mobProjBadge.textContent = curProj ? `${curProj.summary?.task_done || 0}/${curProj.summary?.task_total || 0}` : `${state.projects.length}`;
    const mobAlertBadge = document.getElementById('mobAlertBadge');
    if (mobAlertBadge) {
      state._mobInboxCount = alertTotal;
      syncMobAlertBadge();
    }
    const mobThrBadge = document.getElementById('mobThreadBadge');
    if (mobThrBadge) { mobThrBadge.textContent = alertTotal; mobThrBadge.hidden = alertTotal === 0; }
    const mobMoreSseTxt = document.getElementById('mobMoreSseTxt');
    if (mobMoreSseTxt) mobMoreSseTxt.textContent = state.sseConnected ? 'SSE 실시간 연결됨' : 'API 연결됨';

    updateBreadcrumb();
  }

  function currentTabItemCount() {
    if (state.tab === 'portfolio') return (state.projects || []).length;
    if (state.tab === 'tasks') return (state.tasks || []).length;
    if (state.tab === 'areas') return (state.areas || []).length;
    if (state.tab === 'threads') return (state.threads || []).length;
    if (state.tab === 'devices') return (state.devices || []).length;
    if (state.tab === 'wbs') return (state.wbs?.milestones || []).length;
    if (state.tab === 'inflight') {
      return (state.inflight?.sections || []).reduce((acc, s) => acc + (s.items || []).length, 0);
    }
    return 0;
  }

  function defaultTaskFacets() {
    return { status: '', priority: '', area: '', assignee: '', host: '', late: false, blockedOnly: false, withPrOnly: false, mineOnly: false, ids: [] };
  }

  function getCurrentRef() {
    const sel = state.selected;
    if (!sel || !sel.type || !sel.id) return { kind: '', id: '' };
    const isVisible = isMobileViewport()
      ? Boolean(document.getElementById('rightInspector')?.classList.contains('mob-open'))
      : Boolean(state.desktopInspOpen);
    if (!isVisible && !state._navCommittingRef) return { kind: '', id: '' };
    const kind = normalizeRefKind(sel.type);
    if (!kind) return { kind: '', id: '' };
    return { kind, id: String(sel.id) };
  }

  function currentCanonicalStatusFilter() {
    if (state.tab === 'tasks') return (state.taskFacets && state.taskFacets.status) || '';
    if (state.tab === 'wbs') return (state.wbsQuickFilter && state.wbsQuickFilter !== 'all') ? state.wbsQuickFilter : '';
    if (state.tab === 'areas') return (state.areaFilter && state.areaFilter !== 'all') ? state.areaFilter : '';
    if (state.tab === 'inflight') return (state.infStageFilter && state.infStageFilter !== 'all') ? state.infStageFilter : '';
    if (state.tab === 'portfolio') return (state.pfFilter && state.pfFilter !== 'all') ? state.pfFilter : '';
    if (state.tab === 'threads') return (state.roomCategory && state.roomCategory !== 'all') ? state.roomCategory : '';
    if (state.tab === 'devices') return state.teamStatusFilter || '';
    return '';
  }

  function buildNavHistorySnapshot(scrollTopOverride = null) {
    const mv = document.getElementById('mainView');
    const st = (typeof scrollTopOverride === 'number' && Number.isFinite(scrollTopOverride))
      ? Math.max(0, Math.round(scrollTopOverride))
      : (mv ? Math.max(0, Math.round(mv.scrollTop || 0)) : 0);
    const ref = getCurrentRef();
    const f = state.taskFacets || defaultTaskFacets();
    return {
      __ptNav: true,
      tab: state.tab || 'portfolio',
      project: state.projectId || '',
      milestone: state.milestoneId || '',
      area: f.area || '',
      assignee: f.assignee || '',
      priority: f.priority || '',
      late: Boolean(f.late || (state.tab === 'wbs' && state.wbsQuickFilter === 'overdue')),
      status: currentCanonicalStatusFilter(),
      q: state.search || '',
      pf: state.pfFilter || 'all',
      istg: state.infStageFilter || 'all',
      rkind: state.roomKindFilter || 'all',
      threadViewMode: state.threadViewMode === 'room' ? 'room' : 'inbox',
      mine: Boolean(f.mineOnly),
      host: f.host || '',
      blockedOnly: Boolean(f.blockedOnly),
      withPrOnly: Boolean(f.withPrOnly),
      ids: Array.isArray(f.ids) ? f.ids.map(x => String(x || '').trim()).filter(Boolean) : [],
      wbsQf: state.wbsQuickFilter || 'all',
      areaFilter: state.areaFilter || 'all',
      roomCategory: state.roomCategory || 'all',
      roomAreaFilter: state.roomAreaFilter || '',
      roomPeerFilter: state.roomPeerFilter || '',
      teamStatusFilter: state.teamStatusFilter || '',
      infOneWayOnly: Boolean(state.infOneWayOnly),
      devDeskView: state.devDeskView || 'all',
      mobDevPane: state.mobDevPane || 'cards',
      ref_kind: ref.kind,
      ref_id: ref.id,
      scrollTop: st
    };
  }

  function buildUrlHashString() {
    const p = new URLSearchParams();
    const f = state.taskFacets || defaultTaskFacets();
    const status = currentCanonicalStatusFilter();
    const ref = getCurrentRef();
    if (state.tab && state.tab !== 'portfolio') p.set('tab', state.tab);
    if (state.projectId) p.set('project', state.projectId);
    if (state.milestoneId) p.set('milestone', state.milestoneId);
    if (f.area) p.set('area', f.area);
    if (f.assignee) p.set('assignee', f.assignee);
    if (f.host) p.set('host', f.host);
    if (f.priority) p.set('priority', f.priority);
    if (f.late || (state.tab === 'wbs' && state.wbsQuickFilter === 'overdue')) p.set('late', '1');
    if (status) p.set('status', status);
    if (state.tab === 'tasks' && Array.isArray(f.ids) && f.ids.length) p.set('ids', f.ids.filter(Boolean).join(','));
    if (ref.kind && ref.id) {
      p.set('ref_kind', ref.kind);
      p.set('ref_id', ref.id);
    }
    if (state.search.trim()) p.set('q', state.search.trim());
    if (state.pfFilter && state.pfFilter !== 'all') p.set('pf', state.pfFilter);
    if (f.mineOnly) p.set('mine', '1');
    if (state.infStageFilter && state.infStageFilter !== 'all') p.set('istg', state.infStageFilter);
    if (state.roomKindFilter && state.roomKindFilter !== 'all') p.set('rkind', state.roomKindFilter);
    const qsStr = p.toString();
    return qsStr ? `#${qsStr}` : '';
  }

  function saveCurrentHistoryScroll() {
    if (location.protocol === 'file:') return;
    if (location.hash && (location.hash.startsWith('#enroll=') || location.hash.startsWith('#pair='))) return;
    const mv = document.getElementById('mainView');
    const scrollTop = mv ? Math.max(0, Math.round(mv.scrollTop || 0)) : 0;
    const cur = (history.state && typeof history.state === 'object' && history.state.__ptNav)
      ? { ...history.state, scrollTop }
      : buildNavHistorySnapshot(scrollTop);
    try { history.replaceState(cur, '', location.href); } catch {}
  }

  function syncUrlHashState(opts = {}) {
    if (state._suppressHashSync || state._handlingPopstate) return;
    if (opts.mode === 'none') return;
    if (location.protocol === 'file:') return;
    if (location.hash && (location.hash.startsWith('#enroll=') || location.hash.startsWith('#pair='))) return;
    const mode = opts.mode === 'push' ? 'push' : 'replace';
    const targetHash = buildUrlHashString();
    const targetUrl = targetHash || (location.pathname + location.search);
    const snapshot = buildNavHistorySnapshot(opts.scrollTop);
    if (mode === 'push') {
      if (opts.forcePush || location.hash !== targetHash) {
        try { history.pushState(snapshot, '', targetUrl); } catch {}
      } else {
        try { history.replaceState(snapshot, '', targetUrl); } catch {}
      }
      return;
    }
    try { history.replaceState(snapshot, '', targetUrl); } catch {}
  }

  function syncSearchInputUi() {
    const sInp = document.getElementById('globalSearchInput');
    const sClr = document.getElementById('btnClearSearch');
    const sKbd = document.getElementById('searchKbdHint');
    if (sInp && sInp.value !== state.search) sInp.value = state.search;
    if (sClr) sClr.hidden = !state.search;
    if (sKbd) sKbd.hidden = Boolean(state.search);
  }

  function hydrateStateFromUrlHash(historySnap = null) {
    const raw = (location.hash || '').replace(/^#/, '');
    if (raw.startsWith('enroll=') || raw.startsWith('pair=')) return;
    const sp = new URLSearchParams(location.search || '');
    const snap = (historySnap && typeof historySnap === 'object' && historySnap.__ptNav) ? historySnap : null;
    if (snap) {
      state.tab = resolveLegacyTab(snap.tab);
      state.projectId = String(snap.project || '');
      state.milestoneId = String(snap.milestone || '');
      state.search = String(snap.q || '');
      state.pfFilter = ['all', 'risk', 'active', 'done'].includes(snap.pf) ? snap.pf : 'all';
      state.wbsQuickFilter = ['all', 'running', 'blocked', 'overdue', 'spec'].includes(snap.wbsQf) ? snap.wbsQf : (snap.late ? 'overdue' : 'all');
      state.areaFilter = ['all', 'pending', 'drift', 'approved'].includes(snap.areaFilter) ? snap.areaFilter : 'all';
      state.infStageFilter = ['all', 'need_you', 'failing', 'review', 'shipping', 'landed', 'coding'].includes(snap.istg) ? snap.istg : 'all';
      state.infOneWayOnly = Boolean(snap.infOneWayOnly);
      state.roomKindFilter = ['all', 'blocker', 'risk', 'decision', 'discussion'].includes(snap.rkind) ? snap.rkind : 'all';
      const snapCatMap = { immediate: 'needs_reply', gate: 'needs_reply', cross: 'discussing' };
      const rawSnapCat = snapCatMap[snap.roomCategory] || snap.roomCategory;
      state.roomCategory = ['all', 'needs_reply', 'discussing', 'resolved'].includes(rawSnapCat) ? rawSnapCat : 'all';
      state.roomAreaFilter = String(snap.roomAreaFilter || '');
      state.teamStatusFilter = String(snap.teamStatusFilter || '');
      if (state.tab === 'threads') {
        state.threadViewMode = (snap.threadViewMode === 'room' || state.roomKindFilter !== 'all') ? 'room' : 'inbox';
      }
      state.roomPeerFilter = String(snap.roomPeerFilter || '');
      state.devDeskView = ['all', 'roster', 'topo'].includes(snap.devDeskView) ? snap.devDeskView : 'all';
      state.mobDevPane = ['cards', 'roster', 'topo'].includes(snap.mobDevPane) ? snap.mobDevPane : 'cards';
      state.taskFacets = {
        status: state.tab === 'tasks' ? String(snap.status || '') : '',
        priority: String(snap.priority || ''),
        area: String(snap.area || ''),
        assignee: String(snap.assignee || ''),
        host: String(snap.host || ''),
        late: Boolean(snap.late),
        blockedOnly: Boolean(snap.blockedOnly),
        withPrOnly: Boolean(snap.withPrOnly),
        mineOnly: Boolean(snap.mine),
        ids: Array.isArray(snap.ids) ? snap.ids.map(x => String(x || '').trim()).filter(Boolean) : []
      };
      const rk = normalizeRefKind(snap.ref_kind);
      const rid = String(snap.ref_id || '').trim();
      state._pendingRef = (rk && rid) ? { kind: rk, id: rid } : null;
      syncSearchInputUi();
      return;
    }
    if (!raw && !sp.get('tab') && !sp.get('ref_kind')) {
      state.tab = 'portfolio';
      state.projectId = '';
      state.milestoneId = '';
      state.search = '';
      state.pfFilter = 'all';
      state.wbsQuickFilter = 'all';
      state.areaFilter = 'all';
      state.infStageFilter = 'all';
      state.infOneWayOnly = false;
      state.roomCategory = 'all';
      state.roomKindFilter = 'all';
      state.roomPeerFilter = '';
      state.devDeskView = 'all';
      state.mobDevPane = 'cards';
      state.taskFacets = defaultTaskFacets();
      state._pendingRef = null;
      syncSearchInputUi();
      return;
    }
    const p = new URLSearchParams(raw);
    const getParam = k => {
      const hv = p.get(k);
      if (hv !== null && hv !== '') return hv;
      const sv = sp.get(k);
      return sv !== null ? sv : '';
    };
    const t = getParam('tab');
    const tLow = String(t || '').trim().toLowerCase();
    state.tab = resolveLegacyTab(t);
    state.devDeskView = tLow === 'people' ? 'roster' : 'all';
    state.mobDevPane = tLow === 'people' ? 'roster' : 'cards';
    state.projectId = getParam('project');
    state.milestoneId = getParam('milestone');
    state.search = getParam('q');
    const pf = getParam('pf');
    const statusRaw = getParam('status') || getParam('tstat');
    const statusClean = /^[a-z0-9_|,-]{1,64}$/i.test(statusRaw.trim()) ? statusRaw.trim() : '';
    const idsRaw = getParam('ids');
    const idsVal = idsRaw ? idsRaw.split(',').map(x => x.trim()).filter(Boolean) : [];
    const lateFlag = getParam('late') === '1' || getParam('late') === 'true';
    const areaVal = getParam('area');
    const assigneeVal = getParam('assignee');
    const hostVal = getParam('host');
    const prioVal = getParam('priority').toUpperCase();
    const mineOnly = getParam('mine') === '1';

    state.pfFilter = ['all', 'risk', 'active', 'done'].includes(pf)
      ? pf
      : (state.tab === 'portfolio' && ['all', 'risk', 'active', 'done'].includes(statusClean) ? statusClean : 'all');
    state.wbsQuickFilter = (state.tab === 'wbs' && (lateFlag || statusClean === 'late' || statusClean === 'overdue'))
      ? 'overdue'
      : (state.tab === 'wbs' && ['all', 'running', 'blocked', 'overdue', 'spec'].includes(statusClean) ? statusClean : 'all');
    state.areaFilter = (state.tab === 'areas' && ['all', 'pending', 'drift', 'approved'].includes(statusClean)) ? statusClean : 'all';
    const istg = getParam('istg');
    state.infStageFilter = ['all', 'need_you', 'failing', 'review', 'shipping', 'landed', 'coding'].includes(istg)
      ? istg
      : (state.tab === 'inflight' && ['all', 'need_you', 'failing', 'review', 'shipping', 'landed', 'coding'].includes(statusClean) ? statusClean : 'all');
    const rkind = getParam('rkind');
    state.roomKindFilter = ['all', 'blocker', 'risk', 'decision', 'discussion'].includes(rkind) ? rkind : 'all';
    const legacyCatMap = { immediate: 'needs_reply', gate: 'needs_reply', cross: 'discussing' };
    const mappedCat = legacyCatMap[statusClean] || statusClean;
    state.roomCategory = (state.tab === 'threads' && ['all', 'needs_reply', 'discussing', 'resolved'].includes(mappedCat)) ? mappedCat : 'all';
    state.roomAreaFilter = (state.tab === 'threads' && areaVal) ? areaVal : '';
    state.teamStatusFilter = (state.tab === 'devices' && statusClean) ? statusClean : '';
    if (state.tab === 'threads') {
      const modeParam = getParam('mode') || getParam('view');
      if (state.roomKindFilter !== 'all' || modeParam === 'room' || (state.roomCategory !== 'all')) {
        state.threadViewMode = 'room';
      } else {
        state.threadViewMode = 'inbox';
      }
    }
    if (state.tab === 'threads' && assigneeVal) state.roomPeerFilter = assigneeVal;
    else state.roomPeerFilter = '';

    const taskStatus = state.tab === 'tasks' ? statusClean : (p.get('tstat') || '');
    state.taskFacets = {
      status: taskStatus,
      priority: prioVal,
      area: areaVal,
      assignee: assigneeVal,
      host: hostVal,
      late: lateFlag,
      blockedOnly: false,
      withPrOnly: false,
      mineOnly,
      ids: state.tab === 'tasks' ? idsVal : []
    };
    const rk = normalizeRefKind(getParam('ref_kind'));
    const rid = getParam('ref_id').trim();
    state._pendingRef = (rk && rid) ? { kind: rk, id: rid } : null;
    syncSearchInputUi();
  }

  function cirCapacityRingHtml(pct, color = 'var(--klic-accent)') {
    const n = Math.max(0, Math.min(100, Number(pct) || 0));
    const filled = ((n / 100) * 37.7).toFixed(1);
    return `<svg class="cir-cap-ring" width="16" height="16" viewBox="0 0 16 16" aria-hidden="true"><circle cx="8" cy="8" r="6" fill="none" stroke="var(--border)" stroke-width="2.2"></circle><circle cx="8" cy="8" r="6" fill="none" stroke="${color}" stroke-width="2.2" stroke-linecap="round" stroke-dasharray="${filled} 37.7" transform="rotate(-90 8 8)"></circle></svg>`;
  }

  function closeCirInlinePopover() {
    const pop = document.getElementById('cirInlinePopover');
    if (!pop) return;
    if (pop._cirAbort) pop._cirAbort.abort();
    pop.remove();
  }

  function openCirInlinePopover(anchorEl, title, options, onPick) {
    const opts = Array.isArray(options) ? options : [];
    if (typeof isMobileViewport === 'function' && isMobileViewport() && typeof openMobActionSheet === 'function') {
      let lastMobGroup = '';
      const bodyHtml = `<div class="mob-sheet-list">${opts.map((opt, idx) => {
        const grp = opt.group ? String(opt.group) : '';
        const grpHtml = (grp && grp !== lastMobGroup) ? `<div class="cir-pop-group">${esc(grp)}</div>` : '';
        lastMobGroup = grp;
        const label = String(opt.label ?? opt.value ?? '');
        const sub = opt.sub ? `<span class="muted" style="font-size:12px">${esc(String(opt.sub))}</span>` : '';
        return `${grpHtml}<button type="button" class="mob-sheet-row${opt.active ? ' active' : ''}" data-cir-mob-idx="${idx}"><span>${esc(label)}</span>${sub}</button>`;
      }).join('')}</div>`;
      openMobActionSheet(title, bodyHtml, '', body => {
        body.querySelectorAll('[data-cir-mob-idx]').forEach(btn => btn.addEventListener('click', () => {
          const opt = opts[Number(btn.dataset.cirMobIdx)];
          if (typeof closeMobActionSheet === 'function') closeMobActionSheet();
          if (opt) onPick(String(opt.value ?? ''));
        }));
      });
      return;
    }

    closeCirInlinePopover();
    let lastDeskGroup = '';
    const itemsHtml = opts.map(opt => {
      const grp = opt.group ? String(opt.group) : '';
      const grpHtml = (grp && grp !== lastDeskGroup) ? `<div class="cir-pop-group" role="presentation">${esc(grp)}</div>` : '';
      lastDeskGroup = grp;
      const value = String(opt.value ?? '');
      const label = String(opt.label ?? value);
      const sub = opt.sub ? `<span class="cir-pop-sub">${esc(String(opt.sub))}</span>` : '';
      return `${grpHtml}<button type="button" class="cir-pop-item${opt.active ? ' is-active' : ''}" role="menuitem" data-cir-opt="${esc(value)}"><span>${esc(label)}</span>${sub}</button>`;
    }).join('');
    const mount = document.createElement('div');
    mount.innerHTML = `<div id="cirInlinePopover" class="cir-pop" role="menu" aria-label="${esc(title)}"><div class="cir-pop-head">${esc(title)}</div>${itemsHtml}</div>`;
    const pop = mount.firstElementChild;
    document.body.appendChild(pop);

    const rect = anchorEl.getBoundingClientRect();
    const pw = pop.offsetWidth || 176;
    const ph = pop.offsetHeight || 120;
    let left = Math.min(Math.max(12, rect.left), Math.max(12, window.innerWidth - pw - 12));
    let top = rect.bottom + 6;
    if (top + ph > window.innerHeight - 12) top = rect.top - ph - 6;
    top = Math.min(Math.max(12, top), Math.max(12, window.innerHeight - ph - 12));
    pop.style.left = `${left}px`;
    pop.style.top = `${top}px`;

    pop.querySelectorAll('[data-cir-opt]').forEach(btn => btn.addEventListener('click', () => {
      const picked = btn.getAttribute('data-cir-opt') ?? '';
      closeCirInlinePopover();
      onPick(picked);
    }));

    const ac = new AbortController();
    pop._cirAbort = ac;
    setTimeout(() => {
      if (!pop.isConnected) return;
      document.addEventListener('click', ev => {
        if (!pop.contains(ev.target) && ev.target !== anchorEl && !anchorEl.contains(ev.target)) closeCirInlinePopover();
      }, { signal: ac.signal });
      const mainView = document.getElementById('mainView');
      if (mainView) mainView.addEventListener('scroll', () => closeCirInlinePopover(), { signal: ac.signal, capture: true });
    }, 0);
  }

  function collectCirAssignees(projectId) {
    const rows = [{ value: '', label: '담당 없음', sub: '담당 해제', group: '' }];
    getActiveHumanPeople(projectId).forEach(h => {
      rows.push({ value: h.value, label: h.label, sub: h.sub || '사람', group: '사람' });
    });
    getActiveAgentAssignees(projectId).forEach(a => {
      rows.push({ value: a.value, label: a.label, sub: a.sub || '에이전트', group: '에이전트' });
    });
    return rows;
  }

  function cirFindTaskById(tid) {
    const pools = Array.isArray(state.tasks) ? state.tasks.slice() : [];
    ((state.wbs && state.wbs.milestones) || []).forEach(m => (m.tasks || []).forEach(t => pools.push(t)));
    ((state.wbs && state.wbs.unassigned_tasks) || []).forEach(t => pools.push(t));
    return pools.find(t => String(t.task_id || t.id || '') === String(tid));
  }

  function cirToast(msg, kind = 'ok', action = null) {
    if (typeof toast === 'function') toast(msg, kind, action);
  }

  async function cirTaskApi(path, method, payload) {
    return api(path, {
      method,
      body: JSON.stringify(payload)
    });
  }

  async function cirAfterTaskMutation(msg, action = null) {
    cirToast(msg, 'ok', action);
    if (typeof refreshAll === 'function') await refreshAll();
  }

  document.addEventListener('click', async e => {
    const btn = e.target && e.target.closest ? e.target.closest('[data-cir-pick]') : null;
    if (!btn) return;
    e.stopPropagation();
    e.preventDefault();
    const kind = btn.dataset.cirPick;
    const tid = btn.dataset.taskId;
    const t = cirFindTaskById(tid);

    if (kind === 'status') {
      const options = [
        { value: 'queued', label: '대기' },
        { value: 'running', label: '실행 중' },
        { value: 'verifying', label: '검증 중' },
        { value: 'blocked', label: '차단됨' },
        { value: 'done', label: '완료' }
      ].map(o => Object.assign({}, o, { active: (t && t.status) === o.value }));
      openCirInlinePopover(btn, '상태 변경', options, async picked => {
        try {
          const r = await transitionTaskWithAssigneeGuard(t || { task_id: tid }, picked, {
            onSuccess: async res => {
              await cirAfterTaskMutation('상태를 변경했습니다', undoToastAction(res?._undoEntryId));
            }
          });
          if (r && r.prompted) return;
        } catch (err) {
          cirToast(`상태 변경 실패: ${typeof humanErrorKo === 'function' ? humanErrorKo(err) : (err.message || err)}`, 'err');
        }
      });
      return;
    }

    if (kind === 'priority') {
      const options = [
        { value: 'P0', label: '긴급' },
        { value: 'P1', label: '높음' },
        { value: 'P2', label: '보통' }
      ].map(o => Object.assign({}, o, { active: (t && t.priority) === o.value }));
      openCirInlinePopover(btn, '우선순위 변경', options, async picked => {
        try {
          const r = await cirTaskApi(`/api/tasks/${encodeURIComponent(tid)}`, 'PATCH', { priority: picked });
          await cirAfterTaskMutation('우선순위를 변경했습니다', undoToastAction(r?._undoEntryId));
        } catch (err) {
          cirToast(`우선순위 변경 실패: ${typeof humanErrorKo === 'function' ? humanErrorKo(err) : (err.message || err)}`, 'err');
        }
      });
      return;
    }

    if (kind === 'assignee') {
      const curVal = getTaskAssigneeValue(t);
      const options = collectCirAssignees((t && t.project_id) || state.projectId).map(o => Object.assign({}, o, { active: curVal === o.value }));
      openCirInlinePopover(btn, '담당자 변경', options, async picked => {
        try {
          const payload = buildAssigneePatchPayload(picked);
          if (t && t.version !== undefined && t.version !== null && Number.isFinite(Number(t.version))) {
            payload.expected_version = Number(t.version);
          }
          const r = await cirTaskApi(`/api/tasks/${encodeURIComponent(tid)}`, 'PATCH', payload);
          await cirAfterTaskMutation('담당자를 변경했습니다', undoToastAction(r?._undoEntryId));
        } catch (err) {
          cirToast(`담당자 변경 실패: ${typeof humanErrorKo === 'function' ? humanErrorKo(err) : (err.message || err)}`, 'err');
        }
      });
    }
  });

  function updateBreadcrumb() {
    const bc = document.getElementById('bottomBreadcrumb');
    if (!bc) {
      syncUrlHashState();
      return;
    }
    const pName = state.projectId
      ? (state.projects.find(p => p.project_id === state.projectId)?.name || state.projectId)
      : '전체 포트폴리오';
    const tMeta = TAB_META[state.tab] || { label: state.tab };
    const selTxt = state.selected ? ` <span aria-hidden="true">&gt;</span> <b>${esc(truncText(state.selected.title || state.selected.id, 34))}</b>` : '';
    const cnt = currentTabItemCount();
    bc.innerHTML = `<button type="button" class="bc-btn" id="bcProjJump" title="포트폴리오로 이동">${esc(pName)}</button><span aria-hidden="true">&gt;</span><button type="button" class="bc-btn" id="bcTabJump" title="현재 뷰 맨 위로">${esc(tMeta.label)}</button>${selTxt}<span class="bc-cnt">${cnt}건</span>`;
    bc.querySelector('#bcProjJump')?.addEventListener('click', () => switchTab('portfolio'));
    bc.querySelector('#bcTabJump')?.addEventListener('click', () => {
      const mv = document.getElementById('mainView');
      if (mv) mv.scrollTo({ top: 0, behavior: 'smooth' });
    });
    syncUrlHashState();
  }

  function loadSideCollapsed() {
    try {
      if (localStorage.getItem('pt.side.collapsed') === null) return new Set(['need', 'active', 'milestones', 'areas', 'saved']);
      return new Set(JSON.parse(localStorage.getItem('pt.side.collapsed') || '[]'));
    }
    catch { return new Set(['need', 'active', 'milestones', 'areas', 'saved']); }
  }
  function saveSideCollapsed(setObj) {
    try { localStorage.setItem('pt.side.collapsed', JSON.stringify(Array.from(setObj))); } catch {}
  }
  function loadSavedViews() {
    try {
      const arr = JSON.parse(localStorage.getItem('pt.saved.views') || '[]');
      return Array.isArray(arr) ? arr : [];
    } catch { return []; }
  }
  function saveSavedViews(arr) {
    try { localStorage.setItem('pt.saved.views', JSON.stringify(arr.slice(0, 12))); } catch {}
  }

  async function applySavedView(sv) {
    if (!sv) return;
    const rawTab = String(sv.tab || 'portfolio').trim().toLowerCase();
    const canonicalTab = resolveLegacyTab(rawTab);
    const nextProj = String(sv.projectId ?? sv.project ?? '');
    const nextMs = String(sv.milestoneId ?? sv.milestone ?? '');
    const nextQ = String(sv.search ?? sv.q ?? '');
    const rkind = String(sv.rkind ?? sv.roomKindFilter ?? '').trim().toLowerCase();
    const istg = String(sv.istg ?? sv.infStageFilter ?? '').trim().toLowerCase();
    const areaFilter = String(sv.areaFilter ?? '').trim().toLowerCase();
    const status = String(sv.status ?? '').trim().toLowerCase();
    const roomCat = String(sv.roomCategory ?? '').trim().toLowerCase();
    const hasRkindFilter = ['blocker', 'risk', 'decision', 'discussion'].includes(rkind);

    const filter = { project: nextProj, milestone: nextMs, q: nextQ };
    if (canonicalTab === 'inflight') {
      const st = ['all', 'need_you', 'failing', 'review', 'shipping', 'landed', 'coding'].includes(istg) ? istg : status;
      if (st && st !== 'all') filter.status = st;
      await openList({ kind: 'pr', filter });
    } else if (canonicalTab === 'areas') {
      const st = ['all', 'pending', 'drift', 'approved'].includes(areaFilter) ? areaFilter : status;
      if (st && st !== 'all') filter.status = st;
      await openList({ kind: 'area', filter });
    } else if (canonicalTab === 'threads') {
      const legacyCatMap = { immediate: 'needs_reply', gate: 'needs_reply', cross: 'discussing' };
      const rawCat = ['all', 'needs_reply', 'discussing', 'resolved', 'immediate', 'gate', 'cross'].includes(roomCat) ? roomCat : status;
      const st = legacyCatMap[rawCat] || rawCat;
      if (st && st !== 'all' && ['needs_reply', 'discussing', 'resolved'].includes(st)) filter.status = st;
      if (hasRkindFilter || sv.threadViewMode === 'room' || (filter.status && filter.status !== 'all')) {
        if (hasRkindFilter) filter.rkind = rkind;
        filter.view = 'room';
      } else {
        filter.view = 'inbox';
      }
      await openList({ kind: 'decision', filter });
    } else {
      state.projectId = nextProj;
      state.milestoneId = nextMs;
      state.search = nextQ;
      syncSearchInputUi();
      await switchTab(canonicalTab || 'portfolio');
    }
    await refreshAll();
  }

  function renderSidebarTree() {
    const el = document.getElementById('subSidebarTree');
    const msList = (state.overview && state.overview.milestones) || [];
    const arList = state.areas || [];
    const activeTasks = (state.tasks || []).filter(t => typeof tasksIsDoing === 'function'
      ? tasksIsDoing(t)
      : (t && (t.status === 'running' || t.status === 'dispatched' || t.status === 'accepted')));
    const sidebarHomeModel = (typeof buildCurrentHomeModel === 'function')
      ? buildCurrentHomeModel(Date.now())
      : null;
    const sidebarInboxItems = sidebarHomeModel ? sidebarHomeModel.inboxItems : [];
    const needCount = sidebarHomeModel ? (sidebarHomeModel.kpiMap.inboxCount ?? sidebarInboxItems.length) : 0;
    const opsNeedYou = state.inflight?.summary?.need_you_count || 0;
    const onlineDevsList = (state.devices || []).filter(d => isDeviceOnline(d));
    const activeDeviceCount = onlineDevsList.length;
    const activeMemberCount = onlineDevsList.reduce((acc, d) => acc + ((d.members || []).length), 0);
    const collapsed = loadSideCollapsed();
    const savedViews = loadSavedViews();
    const pinnedSet = new Set((() => { try { return JSON.parse(localStorage.getItem('pt.proj.pinned') || '[]'); } catch { return []; } })());
    const orderedProjs = [...state.projects].sort((a, b) => Number(pinnedSet.has(b.project_id)) - Number(pinnedSet.has(a.project_id)));

    const secHdr = (key, label, rightHtml = '', tip = '') => {
      const isCol = collapsed.has(key);
      return `<div class="tree-sec-title"><button type="button" class="tree-sec-toggle" data-side-collapse="${key}" aria-expanded="${isCol ? 'false' : 'true'}"${tip ? ` title="${esc(tip)}"` : ''}><span class="chev" aria-hidden="true">▾</span><span>${label}</span></button>${rightHtml}</div>`;
    };

    el.innerHTML = `
      <div class="tree-sec ${collapsed.has('projects') ? 'collapsed' : ''}">
        ${secHdr('projects', `프로젝트 (${state.projects.length})`, `<div style="display:flex;align-items:center;gap:4px"><button type="button" class="btn xs ${state.includeArchived ? 'cyan' : 'ghost'}" id="sideToggleArchived" aria-pressed="${state.includeArchived ? 'true' : 'false'}" title="종료·보관된 프로젝트 표시 전환">${state.includeArchived ? '✓ 보관 표시' : '보관 숨김'}</button><button type="button" class="btn xs ghost" id="sideAddProj" aria-label="새 프로젝트 추가">+</button></div>`)}
        <div class="tree-sec-body">
        <button class="tree-item ${state.projectId === '' ? 'active' : ''}" data-side-proj="">
          <span class="t-left"><span class="dot ok"></span><span class="t-txt">전체 포트폴리오</span></span>
          <span class="t-cnt">${state.projects.length}</span>
        </button>
        ${orderedProjs.map(p => `
          <button class="tree-item ${state.projectId === p.project_id ? 'active' : ''}" data-side-proj="${esc(p.project_id)}">
            <span class="t-left"><span class="dot ${p.status === 'active' ? 'ok' : 'warn'}"></span><span class="t-txt">${pinnedSet.has(p.project_id) ? '★ ' : ''}${esc(p.name)}</span>${p.status === 'archived' ? '<span class="badge" style="margin-left:4px;padding:1px 5px;font-size:10px">보관</span>' : ''}</span>
            <span class="t-cnt">${p.summary?.task_done || 0}/${p.summary?.task_total || 0}</span>
          </button>
        `).join('')}
        </div>
      </div>
      <div class="tree-sec ${collapsed.has('need') ? 'collapsed' : ''}">
        ${secHdr('need', `확인할 일 (${needCount})`, needCount > 0 ? '<span class="dot warn pulse"></span>' : '', '홈·결정 화면과 동일한 확인할 일 목록입니다')}
        <div class="tree-sec-body">
        ${sidebarInboxItems.length > 0 ? `
          ${sidebarInboxItems.map(it => `
            <button type="button" class="tree-item" data-side-inbox-type="${esc(it.targetType === 'inflight' ? 'pr' : it.targetType)}" data-side-inbox-id="${esc(it.targetId)}" title="${esc(it.reason || it.title)}">
              <span class="t-left"><span class="dot ${it.tone === 'danger' ? 'danger' : (it.tone === 'warn' ? 'warn' : (it.tone === 'info' ? 'ok' : ''))}"></span><span class="t-txt">${esc(truncText(it.title, 24))}</span></span>
              <span class="t-cnt">${esc(it.kindLabel)}</span>
            </button>
          `).join('')}
        ` : '<div class="muted" style="padding:3px 8px;font-size:11px;color:var(--emerald)">✓ 확인할 일이 없어요</div>'}
        </div>
      </div>
      ${activeTasks.length ? `
      <div class="tree-sec ${collapsed.has('active') ? 'collapsed' : ''}">
        ${secHdr('active', `하는 중 (${activeTasks.length})`)}
        <div class="tree-sec-body">
        ${activeTasks.slice(0, 5).map(tk => `
          <button class="tree-item" data-side-task="${esc(tk.task_id)}" title="${esc(tk.title)}">
            <span class="t-left"><span class="dot ok pulse"></span><span class="t-txt">${esc(truncText(tk.title, 24))}</span></span>
            <span class="t-cnt">하는 중</span>
          </button>
        `).join('')}
        </div>
      </div>
      ` : ''}
      <div class="tree-sec ${collapsed.has('milestones') ? 'collapsed' : ''}">
        ${secHdr('milestones', `목표 (${msList.length})`)}
        <div class="tree-sec-body">
        ${msList.length ? msList.map(m => {
          const msSideLbl = fmtMilestoneLabel(m, 28);
          const msSideProg = readHubProgress(m);
          const mh = resolveMilestoneHealth(m);
          const msDotCls = mh.health === 'late' ? 'danger' : mh.health === 'at_risk' ? 'warn' : mh.health === 'done' ? 'ok' : '';
          const msTip = `${m.title || m.milestone_id} (${m.milestone_id})${mh.reasons.length ? ` · ${mh.reasons.join(' · ')}` : ''}`;
          return `
          <button class="tree-item ${state.milestoneId === m.milestone_id ? 'active' : ''}" data-side-ms="${esc(m.milestone_id)}" title="${esc(msTip)}">
            <span class="t-left"><span class="dot ${msDotCls}"></span><span class="t-txt">${esc(msSideLbl)}</span></span>
            <span class="t-cnt">${msSideProg.total === 0 ? '할일 없음' : `${msSideProg.pct}%`}</span>
          </button>
        `;
        }).join('') : '<div class="muted" style="padding:4px 8px;font-size:11px">마일스톤 없음</div>'}
        </div>
      </div>
      <div class="tree-sec ${collapsed.has('areas') ? 'collapsed' : ''}">
        ${secHdr('areas', `영역 경계 (${arList.length})`, '', '멀티 에이전트가 충돌 없이 병렬 수정하도록 나눈 파일 경로(glob) 소유 경계입니다')}
        <div class="tree-sec-body">
        ${arList.length ? arList.map(a => `
          <button class="tree-item ${state.selected?.type === 'area' && state.selected?.id === a.area_id ? 'active' : ''}" data-side-area="${esc(a.area_id)}">
            <span class="t-left"><span class="dot ${a.drift_count > 0 ? 'danger' : a.approved_by ? 'ok' : 'warn'}"></span><span class="t-txt">${esc(a.name)}</span></span>
            <span class="t-cnt">${esc(a.branch || '')}</span>
          </button>
        `).join('') : '<div class="muted" style="padding:4px 8px;font-size:11px">영역 없음</div>'}
        </div>
      </div>      ${savedViews.length ? `
      <div class="tree-sec ${collapsed.has('saved') ? 'collapsed' : ''}">
        ${secHdr('saved', `저장된 뷰 (${savedViews.length})`, '<button type="button" class="btn xs ghost" id="btnSaveCurrentView" title="현재 탭·프로젝트·검색 필터 저장" aria-label="현재 뷰 저장">+</button>')}
        <div class="tree-sec-body">
          ${savedViews.map((sv, idx) => `
            <div class="saved-view-row">
              <button type="button" class="tree-item" data-apply-view="${idx}" title="${esc(sv.tab)} · ${esc(sv.search || '필터 없음')}">
                <span class="t-left"><span class="dot ok"></span><span class="t-txt">${esc(sv.name)}</span></span>
                <span class="t-cnt">${esc((TAB_META[sv.tab]?.num) || '')}</span>
              </button>
              <button type="button" class="saved-view-del" data-del-view="${idx}" aria-label="저장된 뷰 삭제" title="삭제">×</button>
            </div>
          `).join('')}
        </div>
      </div>` : `
      <div class="tree-sec">
        <button type="button" class="w2-side-save-empty" id="btnSaveCurrentView" title="현재 탭·프로젝트·검색 필터 저장" aria-label="현재 뷰 저장">+ 현재 필터 뷰 저장</button>
      </div>`}

    `;

    el.querySelectorAll('[data-side-collapse]').forEach(btn => btn.addEventListener('click', () => {
      const k = btn.dataset.sideCollapse;
      const next = loadSideCollapsed();
      if (next.has(k)) next.delete(k); else next.add(k);
      saveSideCollapsed(next);
      renderSidebarTree();
    }));
    el.querySelector('#btnSaveCurrentView')?.addEventListener('click', () => {
      const tabLbl = TAB_META[state.tab]?.label || state.tab;
      const projName = state.projectId ? (state.projects.find(p => p.project_id === state.projectId)?.name || state.projectId) : '전체';
      const defaultName = `${projName} · ${tabLbl}${state.search ? ` (${state.search.trim()})` : ''}`;
      const body = `<div class="f-group"><label class="f-label" for="svNameInput">저장할 뷰 이름</label><input id="svNameInput" class="f-input" type="text" value="${esc(defaultName)}" required autocomplete="off"></div>`;
      openModal('현재 필터 뷰 저장', body, async () => {
        const name = (document.getElementById('svNameInput')?.value || '').trim();
        if (!name) return;
        const list = loadSavedViews();
        list.unshift({
          name,
          tab: state.tab,
          projectId: state.projectId,
          milestoneId: state.milestoneId,
          search: state.search,
          istg: state.infStageFilter || 'all',
          areaFilter: state.areaFilter || 'all',
          rkind: state.roomKindFilter || 'all',
          roomCategory: state.roomCategory || 'all',
          roomAreaFilter: state.roomAreaFilter || '',
          threadViewMode: state.threadViewMode === 'room' ? 'room' : 'inbox'
        });
        saveSavedViews(list);
        closeModal();
        renderSidebarTree();
        toast(`뷰 "${name}" 저장됨`, 'ok');
      });
    });
    el.querySelectorAll('[data-apply-view]').forEach(btn => btn.addEventListener('click', async () => {
      const sv = loadSavedViews()[Number(btn.dataset.applyView)];
      if (!sv) return;
      await applySavedView(sv);
      toast(`저장된 뷰 "${sv.name}" 적용`, 'ok');
    }));
    el.querySelectorAll('[data-del-view]').forEach(btn => btn.addEventListener('click', () => {
      const list = loadSavedViews();
      list.splice(Number(btn.dataset.delView), 1);
      saveSavedViews(list);
      renderSidebarTree();
    }));
    el.querySelector('#sideAddProj')?.addEventListener('click', () => openProjectModal(null));
    el.querySelector('#sideToggleArchived')?.addEventListener('click', async () => {
      await setIncludeArchived(!state.includeArchived);
    });

    el.querySelectorAll('[data-side-inbox-id]').forEach(b => b.addEventListener('click', () => {
      const k = b.dataset.sideInboxType || 'task';
      const id = b.dataset.sideInboxId || '';
      if (id) openRef({ kind: k, id });
    }));
    el.querySelectorAll('[data-side-need-thread]').forEach(b => b.addEventListener('click', () => {
      openRef({ kind: 'thread', id: b.dataset.sideNeedThread });
    }));
    el.querySelectorAll('[data-side-task]').forEach(b => b.addEventListener('click', () => {
      openRef({ kind: 'task', id: b.dataset.sideTask });
    }));
    el.querySelectorAll('[data-side-proj]').forEach(b => b.addEventListener('click', async () => {
      const nextProj = b.dataset.sideProj;
      const nextTab = !nextProj ? 'portfolio' : (state.tab === 'portfolio' ? 'wbs' : state.tab);
      state.projectId = nextProj;
      state.milestoneId = '';
      await switchTab(nextTab);
      await refreshAll();
    }));
    el.querySelectorAll('[data-side-ops]').forEach(b => b.addEventListener('click', () => {
      const ops = b.dataset.sideOps;
      if (ops === 'inflight') openList({ kind: 'pr', filter: state.projectId ? { project: state.projectId } : {} });
      else if (ops === 'areas') openList({ kind: 'area', filter: state.projectId ? { project: state.projectId } : {} });
      else switchTab(ops);
    }));
    el.querySelectorAll('[data-side-ms]').forEach(b => b.addEventListener('click', () => {
      navigateToMilestone(b.dataset.sideMs);
    }));
    el.querySelectorAll('[data-side-area]').forEach(b => b.addEventListener('click', () => {
      openRef({ kind: 'area', id: b.dataset.sideArea });
    }));
  }

  function cssEsc(s) {
    return (typeof CSS !== 'undefined' && typeof CSS.escape === 'function')
      ? CSS.escape(String(s || ''))
      : String(s || '').replace(/["\\]/g, '\\$&');
  }

  function focusMainItem(selectors) {
    const list = Array.isArray(selectors) ? selectors : [selectors];
    requestAnimationFrame(() => {
      let target = null;
      for (const sel of list) {
        target = document.querySelector(`#mainView ${sel}`);
        if (target) break;
      }
      if (!target) return;
      try { target.scrollIntoView({ behavior: 'smooth', block: 'center', inline: 'nearest' }); }
      catch { try { target.scrollIntoView({ block: 'center' }); } catch {} }
      target.classList.remove('side-focus-pulse');
      void target.offsetWidth;
      target.classList.add('side-focus-pulse');
      setTimeout(() => target.classList.remove('side-focus-pulse'), 1500);
    });
  }

  async function navigateToMilestone(mid, projectIdHint = '') {
    if (!mid) return;
    await openRef({ kind: 'milestone', id: mid }, { projectIdHint });
  }

  function closeInspectorDrawer() {
    state.selected = null;
    if (isMobileViewport() && typeof closeMobInspectorSheet === 'function') {
      if (document.getElementById('rightInspector')?.classList.contains('mob-open')) {
        closeMobInspectorSheet();
      }
    }
    setDesktopInspOpen(false);
  }

  function cleanupTabTransitionOverlays(tabName) {
    closeCalMorePopover();
    if (document.getElementById('mobInboxSheet')?.classList.contains('open')) closeMobInboxSheet();
    if (tabName !== 'devices') {
      if (state.mobTopoFullscreen) {
        state.mobTopoFullscreen = false;
        document.getElementById('topoBox')?.classList.remove('mob-fullscreen');
      }
      MobLayerStack.popLayer('topofs');
    }
    if (tabName !== 'areas') {
      if (state.mobGitFullscreen) {
        state.mobGitFullscreen = false;
        document.getElementById('gitGraphBox')?.classList.remove('mob-fullscreen');
      }
      MobLayerStack.popLayer('gitfs');
    }
    if (tabName !== 'threads') {
      if (state.mobRoomPane === 'detail') state.mobRoomPane = 'list';
      state._lastMobRoomPane = 'list';
      state._mobRoomListScrollY = 0;
      MobLayerStack.popLayer('room-detail');
    }
    MobLayerStack.syncChrome();
  }

  function openPersonInspector(person) {
    const pid = String((person && (person.person_id || person.id)) || 'owner').trim();
    const displayName = String((person && (person.display_name || person.name)) || (pid === 'owner' ? '대표' : pid)).trim();
    const assigned = (state.tasks || []).filter(t => isHumanAssignedTask(t) && String(t.assignee_person_id || '').trim() === pid);
    const activeAssigned = assigned.filter(t => !isTaskProgressDoneStatus(t.status) && t.status !== 'cancelled');
    setInspector('팀원', displayName, `
      <div class="insp-sec">
        <h4>기본 정보</h4>
        <div style="font-size:12px"><b>이름:</b> ${esc(displayName)}</div>
        <div style="font-size:11.5px" class="muted"><b>ID:</b> <code>${esc(pid)}</code> · ${esc((person && person.role) || (pid === 'owner' ? 'owner' : 'member'))}</div>
        <div style="margin-top:6px;display:flex;gap:6px;flex-wrap:wrap">
          ${countHtml({ kind: 'task', filter: { assignee: pid }, count: activeAssigned.length, label: `진행 중 ${activeAssigned.length}건` })}
          ${countHtml({ kind: 'task', filter: { assignee: pid }, count: assigned.length, label: `전체 ${assigned.length}건` })}
        </div>
      </div>
      <div class="insp-sec">
        <h4>담당 과제 (${assigned.length})</h4>
        ${assigned.length ? assigned.map(t => `
          <div style="font-size:11.5px;display:flex;align-items:center;justify-content:space-between;gap:6px">
            ${refHtml({ kind: 'task', id: t.task_id, label: `${fmtHumanId(t.task_id, 'task')} ${t.title}`, cls: 'btn-link' })}
            ${statusBadge(t.status)}
          </div>
        `).join('') : '<div class="muted" style="font-size:11.5px">담당 중인 과제가 없습니다.</div>'}
      </div>
    `, { type: 'person', id: pid, title: displayName, data: person || { person_id: pid, display_name: displayName } });
  }

  async function openRef(ref, opts = {}) {
    const rawKind = ref && ref.kind;
    const kind = normalizeRefKind(rawKind);
    const id = ref && ref.id !== undefined && ref.id !== null ? String(ref.id).trim() : '';
    if (!kind || !id) return false;

    const fromPopstate = Boolean(opts.fromPopstate);
    const histMode = fromPopstate ? 'none' : (opts.historyMode === 'replace' ? 'replace' : 'push');
    if (histMode === 'push') saveCurrentHistoryScroll();

    const prevSuppress = state._suppressHashSync;
    const prevCommit = state._navCommittingRef;
    state._suppressHashSync = true;
    state._navCommittingRef = true;
    try {
      let targetTab = state.tab;
      let focusSelectors = null;
      let found = false;

      if (kind === 'task') {
        targetTab = 'tasks';
        cleanupTabTransitionOverlays(targetTab);
        state.tab = targetTab;
        syncTabUi();
        const findTask = () => (state.tasks || []).find(t => t && t.task_id === id)
          || ((state.wbs?.milestones || []).flatMap(m => m.tasks || []).find(t => t && t.task_id === id))
          || ((state.wbs?.unscheduled_tasks || []).find(t => t && t.task_id === id));
        let task = findTask();
        if (!task) {
          await loadActiveViewData();
          task = findTask();
        }
        if (!task) {
          try {
            const fetched = await api(`/api/tasks/${encodeURIComponent(id)}`);
            task = (fetched && fetched.task) || (fetched && fetched.task_id ? fetched : null);
          } catch {}
        }
        if (task) {
          found = true;
          await openTaskInspector(task, opts.taskOpts || {});
          focusSelectors = `[data-task-id="${cssEsc(task.task_id)}"]`;
        } else {
          closeInspectorDrawer();
          toast(`할일을 찾을 수 없습니다: ${id}`, 'err');
        }
      } else if (kind === 'milestone') {
        targetTab = 'wbs';
        const msHint = (state.overview?.milestones || []).find(m => m.milestone_id === id)
          || (state.milestones || []).find(m => m.milestone_id === id)
          || (state.wbs?.milestones || []).find(m => m.milestone_id === id);
        const targetProj = opts.projectIdHint || (msHint && msHint.project_id) || '';
        if (!fromPopstate && targetProj && state.projectId !== targetProj) {
          state.projectId = targetProj;
        }
        cleanupTabTransitionOverlays(targetTab);
        state.milestoneId = id;
        state.tab = targetTab;
        state.wbsViewMode = 'gantt';
        state.mobWbsPane = 'tree';
        state.wbsQuickFilter = 'all';
        state.wbsCollapsed.delete(`M:${id}`);
        syncTabUi();
        await loadActiveViewData();
        const ms = (state.wbs?.milestones || []).find(m => m.milestone_id === id)
          || (state.overview?.milestones || []).find(m => m.milestone_id === id)
          || (state.milestones || []).find(m => m.milestone_id === id);
        if (ms) {
          found = true;
          openMilestoneInspector(ms);
          focusSelectors = `[data-wbs-row="ms"][data-id="${cssEsc(ms.milestone_id)}"]`;
        } else {
          closeInspectorDrawer();
          toast(`마일스톤을 찾을 수 없습니다: ${id}`, 'err');
        }
      } else if (kind === 'decision' || kind === 'thread') {
        targetTab = 'threads';
        cleanupTabTransitionOverlays(targetTab);
        state.tab = targetTab;
        state.activeThreadId = id;
        syncTabUi();
        await loadActiveViewData();
        await ensureThreadDetail(id, true);
        const exists = (state.threads || []).some(t => t && t.thread_id === id) || Boolean(state.threadDetails[id]);
        if (exists) {
          found = true;
          await openThreadInspector(id);
          focusSelectors = `[data-room-thread="${cssEsc(id)}"]`;
        } else {
          closeInspectorDrawer();
          toast(`결단·논의를 찾을 수 없습니다: ${id}`, 'err');
        }
      } else if (kind === 'pr') {
        targetTab = 'inflight';
        cleanupTabTransitionOverlays(targetTab);
        state.tab = targetTab;
        syncTabUi();
        const cleanPrNum = id.replace(/^#/, '');
        const cleanInfId = id.replace(/^INF:/i, '');
        const findPr = () => {
          const items = ((state.inflight && state.inflight.sections) || []).flatMap(s => s.items || []);
          return items.find(it => it && (
            String(it.pr_number || '') === cleanPrNum
            || String(it.id || '') === id
            || String(it.id || '') === cleanInfId
          ));
        };
        let item = findPr();
        if (!item) {
          await loadActiveViewData();
          item = findPr();
        }
        if (item) {
          found = true;
          await openInflightInspector(item);
          focusSelectors = [
            item.id ? `[data-inf-id="${cssEsc(item.id)}"]` : '',
            item.pr_number ? `[data-pr-number="${cssEsc(item.pr_number)}"]` : ''
          ].filter(Boolean);
        } else {
          closeInspectorDrawer();
          toast(`PR을 찾을 수 없습니다: ${id}`, 'err');
        }
      } else if (kind === 'device') {
        targetTab = 'devices';
        cleanupTabTransitionOverlays(targetTab);
        const alreadyOnDevices = state.tab === 'devices';
        state.tab = targetTab;
        if (!fromPopstate && !alreadyOnDevices) {
          state.devDeskView = 'topo';
          state.mobDevPane = 'cards';
        }
        syncTabUi();
        let dev = (state.devices || []).find(d => d && (d.host_id === id || d.display_name === id));
        if (!dev) {
          await loadActiveViewData();
          dev = (state.devices || []).find(d => d && (d.host_id === id || d.display_name === id));
        }
        if (dev) {
          found = true;
          openDeviceInspector(dev, opts.deviceOpts || {});
          focusSelectors = `[data-host-id="${cssEsc(dev.host_id)}"]`;
        } else {
          closeInspectorDrawer();
          toast(`장치를 찾을 수 없습니다: ${id}`, 'err');
        }
      } else if (kind === 'person') {
        targetTab = 'devices';
        cleanupTabTransitionOverlays(targetTab);
        const alreadyOnDevices = state.tab === 'devices';
        state.tab = targetTab;
        if (!fromPopstate && !alreadyOnDevices) {
          state.devDeskView = 'roster';
          state.mobDevPane = 'roster';
        }
        syncTabUi();
        await loadActiveViewData();
        const findMember = () => {
          for (const d of (state.devices || [])) {
            for (const m of (d.members || [])) {
              if (m && (m.peer_id === id || m.agent_id === id || m.display_name === id)) return { m, d };
            }
          }
          return null;
        };
        const hitMember = findMember();
        if (hitMember) {
          found = true;
          openMemberInspector(hitMember.m, hitMember.d);
        } else {
          const hitPerson = (state.people || []).find(p => p && (p.person_id === id || p.id === id || p.display_name === id))
            || (id === 'owner' ? { person_id: 'owner', display_name: '대표', role: 'owner' } : null);
          if (hitPerson) {
            found = true;
            openPersonInspector(hitPerson);
          } else {
            closeInspectorDrawer();
            toast(`팀원을 찾을 수 없습니다: ${id}`, 'err');
          }
        }
      } else if (kind === 'area') {
        targetTab = 'areas';
        cleanupTabTransitionOverlays(targetTab);
        state.tab = targetTab;
        syncTabUi();
        let area = (state.areas || []).find(a => a && (a.area_id === id || a.name === id));
        if (!area) {
          await loadActiveViewData();
          area = (state.areas || []).find(a => a && (a.area_id === id || a.name === id));
        }
        if (area) {
          found = true;
          state.baaldaAreaId = area.area_id;
          openAreaInspector(area);
          focusSelectors = [`[data-aid="${cssEsc(area.area_id)}"]`, `[data-baalda-area="${cssEsc(area.area_id)}"]`, `[data-area-row="${cssEsc(area.area_id)}"]`];
        } else {
          closeInspectorDrawer();
          toast(`영역을 찾을 수 없습니다: ${id}`, 'err');
        }
      } else if (kind === 'project') {
        targetTab = 'portfolio';
        cleanupTabTransitionOverlays(targetTab);
        state.tab = targetTab;
        syncTabUi();
        const proj = (state.projects || []).find(p => p && p.project_id === id);
        if (proj && typeof openProjectInspector === 'function') {
          found = true;
          openProjectInspector(proj);
          focusSelectors = `[data-proj-row="${cssEsc(proj.project_id)}"]`;
        } else {
          closeInspectorDrawer();
        }
      }

      renderMainView();
      renderSidebarTree();
      if (!fromPopstate && focusSelectors) focusMainItem(focusSelectors);
      return found;
    } finally {
      state._navCommittingRef = prevCommit;
      state._suppressHashSync = prevSuppress;
      if (!fromPopstate) {
        syncUrlHashState({ mode: histMode, scrollTop: 0 });
      }
    }
  }
  if (typeof window !== 'undefined') window.openRef = openRef;

  async function openList(spec, opts = {}) {
    const kind = normalizeRefKind(spec && spec.kind);
    if (!kind) return false;
    const filter = parseRefFilter(spec && spec.filter);
    const fromPopstate = Boolean(opts.fromPopstate);
    const histMode = fromPopstate ? 'none' : (opts.historyMode === 'replace' ? 'replace' : 'push');
    if (histMode === 'push') saveCurrentHistoryScroll();

    const kindToTab = {
      task: 'tasks',
      milestone: 'wbs',
      decision: 'threads',
      thread: 'threads',
      pr: 'inflight',
      device: 'devices',
      person: 'devices',
      area: 'areas',
      project: 'portfolio'
    };
    const targetTab = kindToTab[kind] || 'portfolio';
    const prevSuppress = state._suppressHashSync;
    state._suppressHashSync = true;
    try {
      cleanupTabTransitionOverlays(targetTab);
      closeInspectorDrawer();

      if (filter.project !== undefined) state.projectId = String(filter.project || '');
      if (filter.milestone !== undefined) state.milestoneId = String(filter.milestone || '');
      if (filter.q !== undefined) {
        state.search = String(filter.q || '');
        syncSearchInputUi();
      }

      const lateVal = Boolean(filter.late);
      const statusVal = filter.status !== undefined ? String(filter.status || '').trim() : '';
      const areaVal = filter.area !== undefined ? String(filter.area || '').trim() : '';
      const assigneeVal = filter.assignee !== undefined ? String(filter.assignee || '').trim() : '';
      const prioVal = filter.priority !== undefined ? String(filter.priority || '').trim().toUpperCase() : '';

      if (opts.resetFilters !== false) {
        state.taskFacets = defaultTaskFacets();
        state.wbsQuickFilter = 'all';
        state.areaFilter = 'all';
        state.infStageFilter = 'all';
        state.infOneWayOnly = false;
        state.pfFilter = 'all';
        state.roomCategory = 'all';
        state.roomAreaFilter = '';
        state.roomPeerFilter = '';
        state.roomKindFilter = 'all';
        state.teamStatusFilter = '';
      }

      state.taskFacets.area = areaVal;
      state.taskFacets.assignee = assigneeVal;
      state.taskFacets.priority = prioVal;
      state.taskFacets.late = lateVal;
      if (filter.ids !== undefined) {
        state.taskFacets.ids = Array.isArray(filter.ids)
          ? filter.ids.map(x => String(x || '').trim()).filter(Boolean)
          : String(filter.ids || '').split(',').map(x => x.trim()).filter(Boolean);
      } else if (opts.resetFilters !== false) {
        state.taskFacets.ids = [];
      }
      if (filter.host !== undefined) state.taskFacets.host = String(filter.host || '');
      if (filter.mine !== undefined || filter.mineOnly !== undefined) state.taskFacets.mineOnly = Boolean(filter.mine || filter.mineOnly);
      if (filter.blockedOnly !== undefined) state.taskFacets.blockedOnly = Boolean(filter.blockedOnly);
      if (filter.withPrOnly !== undefined) state.taskFacets.withPrOnly = Boolean(filter.withPrOnly);

      if (targetTab === 'tasks') {
        if (statusVal) state.taskFacets.status = statusVal;
      } else if (targetTab === 'wbs') {
        if (lateVal || statusVal === 'late' || statusVal === 'overdue') state.wbsQuickFilter = 'overdue';
        else if (['all', 'running', 'blocked', 'overdue', 'spec'].includes(statusVal)) state.wbsQuickFilter = statusVal;
      } else if (targetTab === 'areas') {
        if (['all', 'pending', 'drift', 'approved'].includes(statusVal)) state.areaFilter = statusVal;
      } else if (targetTab === 'inflight') {
        if (['all', 'need_you', 'failing', 'review', 'shipping', 'landed', 'coding'].includes(statusVal)) state.infStageFilter = statusVal;
        if (filter.oneWayOnly !== undefined) state.infOneWayOnly = Boolean(filter.oneWayOnly);
      } else if (targetTab === 'threads') {
        const legacyCatMap = { immediate: 'needs_reply', gate: 'needs_reply', cross: 'discussing' };
        const mappedCat = legacyCatMap[statusVal] || statusVal;
        if (['all', 'needs_reply', 'discussing', 'resolved'].includes(mappedCat)) state.roomCategory = mappedCat;
        if (areaVal) state.roomAreaFilter = areaVal;
        const rk = String(filter.rkind || filter.threadKind || '').trim();
        if (['all', 'blocker', 'risk', 'decision', 'discussion'].includes(rk)) state.roomKindFilter = rk;
        if (['blocker', 'risk', 'decision', 'discussion'].includes(rk) || filter.view === 'room' || filter.mode === 'room') {
          state.threadViewMode = 'room';
        } else if (opts.resetFilters !== false || filter.view === 'inbox' || filter.mode === 'inbox') {
          state.threadViewMode = 'inbox';
        }
        if (assigneeVal) state.roomPeerFilter = assigneeVal;
      } else if (targetTab === 'devices') {
        state.devDeskView = kind === 'person' ? 'roster' : (filter.pane === 'topo' ? 'topo' : 'all');
        state.mobDevPane = kind === 'person' ? 'roster' : (filter.pane === 'topo' ? 'topo' : 'cards');
        if (statusVal) state.teamStatusFilter = statusVal;
      } else if (targetTab === 'portfolio') {
        if (['all', 'risk', 'active', 'done'].includes(statusVal)) state.pfFilter = statusVal;
      }

      state.tab = targetTab;
      syncTabUi();
      await loadActiveViewData();
      // v0.2.8 item 2: 목록 개수가 1개면 그 상세도 함께 열기 (늦은 목표)
      if (targetTab === 'wbs' && state.wbsQuickFilter === 'overdue') {
        const hm = (typeof buildCurrentHomeModel === 'function') ? buildCurrentHomeModel(Date.now()) : null;
        const lateIds = (hm && hm.kpiMap && Array.isArray(hm.kpiMap.lateMilestoneIds)) ? hm.kpiMap.lateMilestoneIds : [];
        if (lateIds.length === 1) {
          const singleMs = (state.wbs?.milestones || []).find(m => m.milestone_id === lateIds[0])
            || (state.overview?.milestones || []).find(m => m.milestone_id === lateIds[0])
            || (state.milestones || []).find(m => m.milestone_id === lateIds[0]);
          if (singleMs) {
            state.wbsCollapsed.delete(`M:${singleMs.milestone_id}`);
            openMilestoneInspector(singleMs);
          }
        }
      }
      renderMainView();
      renderSidebarTree();
      return true;
    } finally {
      state._suppressHashSync = prevSuppress;
      if (!fromPopstate) {
        syncUrlHashState({ mode: histMode, scrollTop: 0 });
      }
    }
  }

  async function restoreFromHistoryState(historySnap = null) {
    if (state._handlingPopstate) return;
    state._handlingPopstate = true;
    state._suppressHashSync = true;
    try {
      const savedScrollTop = (historySnap && typeof historySnap === 'object' && typeof historySnap.scrollTop === 'number' && Number.isFinite(historySnap.scrollTop))
        ? Math.max(0, Math.round(historySnap.scrollTop))
        : 0;
      hydrateStateFromUrlHash(historySnap);
      const pendingRef = state._pendingRef;
      state._pendingRef = null;
      cleanupTabTransitionOverlays(state.tab);
      syncTabUi();
      await loadActiveViewData();
      if (pendingRef && pendingRef.kind && pendingRef.id) {
        await openRef(pendingRef, { fromPopstate: true });
      } else {
        closeInspectorDrawer();
        renderMainView();
        renderSidebarTree();
      }
      const mv = document.getElementById('mainView');
      if (mv) {
        mv.scrollTop = savedScrollTop;
        requestAnimationFrame(() => {
          mv.scrollTop = savedScrollTop;
        });
      }
    } finally {
      state._suppressHashSync = false;
      state._handlingPopstate = false;
    }
  }

  function syncHomeTitleForProject() {
    if (state.tab !== 'portfolio') return;
    const h = document.querySelector('#mainView .pf-toolbar-desktop h2.sec-title');
    if (!h) return;
    const curProj = state.projectId
      ? (state.projects || []).find(p => p.project_id === state.projectId)
      : null;
    h.textContent = curProj ? curProj.name : '전체 프로젝트';
  }

  function syncContextualTopChrome() {
    const msWrap = document.getElementById('globalMilestoneSel')?.closest('.pill-select');
    if (msWrap) msWrap.classList.toggle('is-ctx-hidden', !['wbs', 'tasks', 'areas', 'inflight'].includes(state.tab));
    const editBtn = document.getElementById('btnEditProjectTop');
    if (editBtn) editBtn.classList.toggle('is-ctx-hidden', !state.projectId);
    const alertChip = document.getElementById('topAlertChip');
    if (alertChip) {
      const hideOnTab = state.tab === 'portfolio' || state.tab === 'threads';
      alertChip.hidden = hideOnTab;
      if (!alertChip._ptKeyBound) {
        alertChip._ptKeyBound = true;
        alertChip.addEventListener('keydown', e => {
          if (e.key === 'Enter' || e.key === ' ') {
            e.preventDefault();
            alertChip.click();
          }
        });
      }
    }
    const inspBtn = document.getElementById('btnToggleInspTop');
    if (inspBtn) {
      inspBtn.hidden = !Boolean(state.selected);
    }
    syncHomeTitleForProject();
  }

  function renderAllViewBackBarHtml(listTitle) {
    const curProj = (state.projects || []).find(p => p.project_id === state.projectId);
    const backLbl = curProj ? `← ${curProj.name}` : '← 전체 프로젝트';
    return `
      <div class="allview-back-bar" role="region" aria-label="${esc(listTitle)} 내비게이션">
        <div class="allview-back-left">
          <button type="button" class="btn sm ghost allview-back-btn" data-allview-back>${esc(backLbl)}</button>
          <span class="allview-back-sep" aria-hidden="true">/</span>
          <span class="allview-back-title">${esc(listTitle)}</span>
        </div>
        <div class="allview-back-right">
          ${curProj
            ? `<button type="button" class="btn xs ghost allview-all-btn" data-allview-allproj>전체 프로젝트 보기</button>`
            : `<span class="badge">전체 프로젝트</span>`}
        </div>
      </div>
    `;
  }

  function bindAllViewBackBar(el) {
    if (!el) return;
    el.querySelector('[data-allview-back]')?.addEventListener('click', async () => {
      if (state.projectId) {
        await openRef({ kind: 'project', id: state.projectId });
      } else {
        await switchTab('portfolio');
      }
    });
    el.querySelector('[data-allview-allproj]')?.addEventListener('click', async () => {
      state.projectId = '';
      state.milestoneId = '';
      syncUrlHashState({ mode: 'replace' });
      await refreshAll();
    });
  }

  function syncTabUi() {
    if (state.tab === 'wbs' || state.tab === 'tasks') state.lastWorkTab = state.tab;
    const highlightedTab = (state.tab === 'areas' || state.tab === 'inflight') ? 'tasks' : state.tab;
    document.querySelectorAll('.folder-tab[data-tab]').forEach(b => {
      const sel = b.dataset.tab === highlightedTab;
      b.setAttribute('aria-selected', sel ? 'true' : 'false');
      b.setAttribute('tabindex', sel ? '0' : '-1');
      b.classList.remove('is-work-tab-active');
      if (sel && typeof b.scrollIntoView === 'function') {
        try { b.scrollIntoView({ inline: 'nearest', block: 'nearest' }); } catch {}
      }
    });
    const mobPrimary = new Set(['portfolio', 'wbs', 'tasks', 'threads', 'devices']);
    document.querySelectorAll('#mobBottomNav [data-mob-tab]').forEach(b => {
      const sel = b.dataset.mobTab === highlightedTab;
      b.classList.toggle('active', sel);
      if (sel) b.setAttribute('aria-current', 'page');
      else b.removeAttribute('aria-current');
    });
    const mobDrawerBtn = document.getElementById('btnMobDrawer');
    if (mobDrawerBtn) {
      mobDrawerBtn.classList.toggle('active', !mobPrimary.has(highlightedTab));
    }
    const mobViewTitle = document.getElementById('mobViewTitle');
    if (mobViewTitle) {
      mobViewTitle.textContent = (TAB_META[state.tab] && TAB_META[state.tab].label) || state.tab;
    }
    const viewSubtitle = document.getElementById('viewSubtitle');
    if (viewSubtitle) viewSubtitle.textContent = (TAB_META[state.tab] && TAB_META[state.tab].sub) || '';
    syncContextualTopChrome();
    updateBreadcrumb();
  }

  function closeCalMorePopover() {
    if (typeof state._closeCalMore === 'function') {
      const fn = state._closeCalMore;
      state._closeCalMore = null;
      fn();
      return;
    }
    const existing = document.getElementById('calMorePopover');
    if (existing) existing.remove();
    MobLayerStack.popLayer('calpop');
  }

  async function switchTab(tabName, opts = {}) {
    const rawKey = String(tabName || '').trim().toLowerCase();
    const canonical = LEGACY_TAB_ALIASES[rawKey] || (TAB_META[tabName] ? tabName : '');
    if (!canonical) return;
    const prevTab = state.tab;
    const prevHadRef = Boolean(state.selected);
    const fromPopstate = Boolean(opts.fromPopstate);
    const shouldPush = !fromPopstate && (opts.historyMode === 'push' || (opts.historyMode !== 'replace' && opts.historyMode !== 'none' && (prevTab !== canonical || prevHadRef)));
    if (shouldPush) saveCurrentHistoryScroll();

    const prevSuppress = state._suppressHashSync;
    state._suppressHashSync = true;
    try {
      if (rawKey === 'people') {
        state.devDeskView = 'roster';
        state.mobDevPane = 'roster';
      }
      tabName = canonical;
      cleanupTabTransitionOverlays(tabName);
      if (prevTab !== tabName && !fromPopstate && !opts.keepSearch && state.search) {
        state.search = '';
        syncSearchInputUi();
      }
      if (!opts.keepSelection) {
        closeInspectorDrawer();
      }
      state.tab = tabName;
      syncTabUi();
      await loadActiveViewData();
      renderMainView();
    } finally {
      state._suppressHashSync = prevSuppress;
      if (!fromPopstate && opts.historyMode !== 'none') {
        syncUrlHashState({ mode: shouldPush ? 'push' : 'replace', scrollTop: 0 });
      }
    }
  }

  function setDesktopInspOpen(open) {
    const prevOpen = Boolean(state.desktopInspOpen);
    state.desktopInspOpen = Boolean(open);
    if (!state.desktopInspOpen) {
      if (state.selected && ['project', 'milestone', 'task', 'area', 'inflight', 'thread', 'device', 'person', 'member'].includes(state.selected.type)) {
        state.selected = null;
      }
    } else if (!state.selected && state.tab === 'portfolio' && Array.isArray(state.projects) && state.projects.length > 0) {
      const cur = state.projects.find(p => p.project_id === state.projectId) || state.projects[0];
      if (cur) {
        state._autoSelecting = true;
        try { openProjectInspector(cur); } finally { state._autoSelecting = false; }
      }
    }
    const root = document.getElementById('appRoot');
    if (root) root.classList.toggle('insp-closed', !state.desktopInspOpen);
    const topBtn = document.getElementById('btnToggleInspTop');
    if (topBtn) {
      topBtn.hidden = !Boolean(state.selected);
      topBtn.setAttribute('aria-pressed', state.desktopInspOpen ? 'true' : 'false');
      topBtn.classList.toggle('active', state.desktopInspOpen);
    }
    const menuBtn = document.getElementById('btnToggleInspMenu');
    if (menuBtn) menuBtn.textContent = state.desktopInspOpen ? '상세 패널 닫기' : '상세 패널 열기';
    applyPlnPeekMode();
    if (prevOpen !== state.desktopInspOpen && !state._autoSelecting) {
      const mv = document.getElementById('mainView');
      if (state.tab === 'portfolio' && mv && state.projects.length) renderPortfolioView(mv);
      // WT-01: 인스펙터 폐쇄/복원 시 할일 보드 카드 선택 상태를 다시 그린다
      if (state.tab === 'tasks' && mv) renderTasksView(mv);
      // OPS-02: 인스펙터 폐쇄/복원 시 PR·배포 카드 선택 상태를 다시 그린다
      if (state.tab === 'inflight' && mv) renderInflightView(mv);
      if (!state.desktopInspOpen && !state._suppressHashSync) syncUrlHashState({ mode: 'replace' });
    }
  }

  function setLayoutMode(mode) {
    if (!['full', 'rail', 'focus'].includes(mode)) mode = 'rail';
    state.layoutMode = mode;
    try { localStorage.setItem('pt.layout.mode', mode); } catch {}
    const root = document.getElementById('appRoot');
    root.classList.remove('mode-rail', 'mode-focus');
    if (mode === 'rail') root.classList.add('mode-rail');
    if (mode === 'focus') root.classList.add('mode-focus');
    document.querySelectorAll('#layoutModeSwitch button').forEach(b => {
      const active = b.dataset.layout === mode;
      b.classList.toggle('active', active);
      b.setAttribute('aria-pressed', active ? 'true' : 'false');
    });
    const isOpen = mode === 'full';
    const sideMenuBtn = document.getElementById('btnToggleSidebarMenu');
    if (sideMenuBtn) sideMenuBtn.textContent = isOpen ? '사이드바 닫기' : '사이드바 열기';
    const sideTopBtn = document.getElementById('btnToggleSidebarTop');
    if (sideTopBtn) {
      sideTopBtn.classList.toggle('active', isOpen);
      sideTopBtn.setAttribute('aria-expanded', isOpen ? 'true' : 'false');
      sideTopBtn.setAttribute('aria-label', isOpen ? '사이드바 접기' : '사이드바 펼치기');
      sideTopBtn.title = isOpen ? '사이드바 접기' : '사이드바 펼치기';
    }
  }

  function flushPanZoomCleanups() {
    if (Array.isArray(state._panZoomCleanups) && state._panZoomCleanups.length) {
      while (state._panZoomCleanups.length) {
        const fn = state._panZoomCleanups.pop();
        try { if (typeof fn === 'function') fn(); } catch {}
      }
    }
  }

  function mountSvgPanZoom({
    viewport,
    stage,
    graphW,
    graphH,
    graphKey,
    viewState,
    btnOut,
    btnIn,
    btnActual,
    btnFit,
    interactiveSelector = '.svg-node-card, .topo-node, [data-approve-area]',
    maxScale = 3.0,
    pad = 18,
    onTransform = null
  }) {
    if (!viewport || !stage || !viewState) return;
    const gw = Math.max(100, Number(graphW) || 820);
    const gh = Math.max(100, Number(graphH) || 220);
    const gKey = graphKey || `${gw}x${gh}`;
    const clampVal = (v, lo, hi) => Math.max(lo, Math.min(hi, v));

    if (viewState.graphKey !== gKey) {
      viewState.mode = 'fit';
      viewState.graphKey = gKey;
    }

    function calcFit(vw, vh) {
      const safeW = Math.max(100, vw - pad * 2);
      const safeH = Math.max(100, vh - pad * 2);
      const s = clampVal(Math.min(safeW / gw, safeH / gh, 1), 0.16, 1);
      return {
        scale: s,
        tx: Math.round((vw - gw * s) / 2),
        ty: Math.round((vh - gh * s) / 2)
      };
    }

    function getBounds(vw, vh) {
      const fit = calcFit(vw, vh);
      const minScale = Math.max(0.14, Math.min(0.35, fit.scale * 0.55));
      return { fit, minScale, maxScale };
    }

    function applyTransform(animate = false) {
      const vw = viewport.clientWidth;
      const vh = viewport.clientHeight;
      if (vw < 20 || vh < 20) return;
      const { fit, minScale, maxScale: hi } = getBounds(vw, vh);
      viewState.scale = clampVal(viewState.scale, minScale, hi);
      const sw = gw * viewState.scale;
      const sh = gh * viewState.scale;
      const minTx = Math.min(pad, vw - sw - pad);
      const maxTx = Math.max(pad, vw - sw - pad);
      const minTy = Math.min(pad, vh - sh - pad);
      const maxTy = Math.max(pad, vh - sh - pad);
      viewState.tx = clampVal(viewState.tx, minTx, maxTx);
      viewState.ty = clampVal(viewState.ty, minTy, maxTy);

      stage.classList.toggle('is-animating', Boolean(animate));
      stage.style.transform = `translate3d(${viewState.tx.toFixed(2)}px, ${viewState.ty.toFixed(2)}px, 0) scale(${viewState.scale.toFixed(4)})`;

      const pct = Math.round(viewState.scale * 100);
      if (btnActual) {
        btnActual.textContent = `${pct}%`;
        btnActual.classList.toggle('active', viewState.mode !== 'fit' && Math.abs(viewState.scale - 1) < 0.015);
      }
      if (btnFit) {
        const isFitNow = viewState.mode === 'fit' || Math.abs(viewState.scale - fit.scale) < 0.012;
        btnFit.classList.toggle('active', isFitNow);
        btnFit.setAttribute('aria-pressed', isFitNow ? 'true' : 'false');
      }
      if (btnOut) btnOut.disabled = viewState.scale <= minScale + 0.005;
      if (btnIn) btnIn.disabled = viewState.scale >= hi - 0.005;
      viewport.dataset.zoomScale = viewState.scale.toFixed(4);
      viewport.dataset.zoomMode = viewState.mode;
      const isMobInteractive = isMobileViewport() && (Boolean(viewport.closest('.mob-fullscreen')) || viewState.scale > fit.scale * 1.05);
      viewport.classList.toggle('mob-pz-interactive', isMobInteractive);
      if (typeof onTransform === 'function') onTransform(viewState);
    }

    function zoomAt(nextScale, fx, fy, animate = false) {
      const vw = viewport.clientWidth;
      const vh = viewport.clientHeight;
      if (vw < 20 || vh < 20) return;
      const { minScale, maxScale: hi } = getBounds(vw, vh);
      const clamped = clampVal(nextScale, minScale, hi);
      const ratio = clamped / (viewState.scale || 1);
      viewState.tx = fx - (fx - viewState.tx) * ratio;
      viewState.ty = fy - (fy - viewState.ty) * ratio;
      viewState.scale = clamped;
      viewState.mode = 'custom';
      applyTransform(animate);
    }

    function fitToViewport(animate = false) {
      const vw = viewport.clientWidth;
      const vh = viewport.clientHeight;
      if (vw < 20 || vh < 20) return;
      const fit = calcFit(vw, vh);
      viewState.scale = fit.scale;
      viewState.tx = fit.tx;
      viewState.ty = fit.ty;
      viewState.mode = 'fit';
      applyTransform(animate);
    }

    function zoomToActual(fx, fy, animate = true) {
      const vw = viewport.clientWidth;
      const vh = viewport.clientHeight;
      if (vw < 20 || vh < 20) return;
      if (typeof fx === 'number' && typeof fy === 'number') {
        zoomAt(1, fx, fy, animate);
        return;
      }
      viewState.scale = 1;
      viewState.tx = gw <= vw ? Math.round((vw - gw) / 2) : pad;
      viewState.ty = gh <= vh ? Math.round((vh - gh) / 2) : pad;
      viewState.mode = 'custom';
      applyTransform(animate);
    }

    // 1. 버튼 제어 (− / %·100% / + / 맞춤)
    btnOut?.addEventListener('click', () => {
      zoomAt(viewState.scale / 1.25, viewport.clientWidth / 2, viewport.clientHeight / 2, true);
    });
    btnIn?.addEventListener('click', () => {
      zoomAt(viewState.scale * 1.25, viewport.clientWidth / 2, viewport.clientHeight / 2, true);
    });
    btnActual?.addEventListener('click', () => zoomToActual(null, null, true));
    btnFit?.addEventListener('click', () => fitToViewport(true));

    // 2. 마우스 스크롤 & 트랙패드 핀치 확대/축소 (커서 포컬 포인트 기준)
    viewport.addEventListener('wheel', e => {
      e.preventDefault();
      const rect = viewport.getBoundingClientRect();
      const fx = e.clientX - rect.left;
      const fy = e.clientY - rect.top;
      let dy = e.deltaY;
      if (e.deltaMode === 1) dy *= 16;
      else if (e.deltaMode === 2) dy *= 240;
      const clampedDy = clampVal(dy, -180, 180);
      const intensity = e.ctrlKey ? 0.01 : 0.0022;
      const factor = Math.exp(-clampedDy * intensity);
      zoomAt(viewState.scale * factor, fx, fy, false);
    }, { passive: false });
    viewport.addEventListener('gesturestart', e => e.preventDefault(), { passive: false });

    // 3. 마우스/펜 드래그 패닝 (노드 클릭·호버 스포트라이트 방해 없음 · 리스너 자동 정리)
    let dragPtrId = null;
    let dragStartX = 0, dragStartY = 0, dragStartTx = 0, dragStartTy = 0;
    let dragMoved = false;
    let suppressClickUntil = 0;

    const onWinPointerMove = e => {
      if (dragPtrId === null || e.pointerId !== dragPtrId) return;
      const dx = e.clientX - dragStartX;
      const dy = e.clientY - dragStartY;
      if (!dragMoved && Math.hypot(dx, dy) > 5) {
        dragMoved = true;
        viewport.classList.add('is-panning');
      }
      if (!dragMoved) return;
      viewState.tx = dragStartTx + dx;
      viewState.ty = dragStartTy + dy;
      viewState.mode = 'custom';
      applyTransform(false);
    };
    const onWinPointerUp = e => {
      if (dragPtrId === null || e.pointerId !== dragPtrId) return;
      if (dragMoved) suppressClickUntil = performance.now() + 180;
      dragPtrId = null;
      dragMoved = false;
      viewport.classList.remove('is-panning');
      window.removeEventListener('pointermove', onWinPointerMove);
      window.removeEventListener('pointerup', onWinPointerUp);
      window.removeEventListener('pointercancel', onWinPointerUp);
    };
    viewport.addEventListener('pointerdown', e => {
      if (e.pointerType === 'touch' || e.button !== 0) return;
      dragPtrId = e.pointerId;
      dragStartX = e.clientX;
      dragStartY = e.clientY;
      dragStartTx = viewState.tx;
      dragStartTy = viewState.ty;
      dragMoved = false;
      window.addEventListener('pointermove', onWinPointerMove);
      window.addEventListener('pointerup', onWinPointerUp);
      window.addEventListener('pointercancel', onWinPointerUp);
    });

    // 4. 모바일 두 손가락 핀치 확대/축소 + 투핑거/원핑거 패닝 (모바일 맞춤 줌에서는 세로 1핑거 페이지 스크롤 통과)
    let touchMode = 'none';
    let touchAxis = null; // null | 'scroll' | 'pan'
    let tStartX = 0, tStartY = 0, tStartTx = 0, tStartTy = 0, tMoved = false;
    let pinchPrevDist = 0, pinchPrevMidX = 0, pinchPrevMidY = 0;

    const isFitScrollPassthrough = () => {
      if (!isMobileViewport() || viewport.closest('.mob-fullscreen')) return false;
      const vw = viewport.clientWidth;
      const vh = viewport.clientHeight;
      if (vw < 20 || vh < 20) return false;
      return viewState.scale <= getBounds(vw, vh).fit.scale * 1.05;
    };

    const touchMetrics = touches => {
      const a = touches[0], b = touches[1];
      return {
        dist: Math.max(1, Math.hypot(b.clientX - a.clientX, b.clientY - a.clientY)),
        midX: (a.clientX + b.clientX) / 2,
        midY: (a.clientY + b.clientY) / 2
      };
    };

    viewport.addEventListener('touchstart', e => {
      if (e.touches.length === 2) {
        if (e.cancelable) e.preventDefault();
        const m = touchMetrics(e.touches);
        touchMode = 'pinch';
        touchAxis = null;
        pinchPrevDist = m.dist;
        pinchPrevMidX = m.midX;
        pinchPrevMidY = m.midY;
        tMoved = true;
        viewport.classList.add('is-panning');
      } else if (e.touches.length === 1) {
        const t = e.touches[0];
        touchMode = 'pan';
        touchAxis = null;
        tStartX = t.clientX;
        tStartY = t.clientY;
        tStartTx = viewState.tx;
        tStartTy = viewState.ty;
        tMoved = false;
      }
    }, { passive: false });

    viewport.addEventListener('touchmove', e => {
      if (e.touches.length === 2) {
        if (e.cancelable) e.preventDefault();
        const m = touchMetrics(e.touches);
        if (touchMode !== 'pinch') {
          touchMode = 'pinch';
          touchAxis = null;
          pinchPrevDist = m.dist;
          pinchPrevMidX = m.midX;
          pinchPrevMidY = m.midY;
          return;
        }
        const rect = viewport.getBoundingClientRect();
        const fx = m.midX - rect.left;
        const fy = m.midY - rect.top;
        viewState.tx += (m.midX - pinchPrevMidX);
        viewState.ty += (m.midY - pinchPrevMidY);
        zoomAt(viewState.scale * (m.dist / Math.max(1, pinchPrevDist)), fx, fy, false);
        pinchPrevDist = m.dist;
        pinchPrevMidX = m.midX;
        pinchPrevMidY = m.midY;
        tMoved = true;
      } else if (e.touches.length === 1 && touchMode === 'pan') {
        const t = e.touches[0];
        const dx = t.clientX - tStartX;
        const dy = t.clientY - tStartY;
        if (isFitScrollPassthrough()) {
          if (touchAxis === 'scroll') return;
          if (!touchAxis) {
            if (Math.hypot(dx, dy) <= 6) return;
            if (Math.abs(dy) >= Math.abs(dx) * 0.85) {
              touchAxis = 'scroll';
              return;
            }
            if (Math.abs(dx) > Math.abs(dy) * 1.15) {
              touchAxis = 'pan';
            } else {
              touchAxis = 'scroll';
              return;
            }
          }
          if (touchAxis === 'pan') {
            if (!tMoved) {
              tMoved = true;
              viewport.classList.add('is-panning');
            }
            if (e.cancelable) e.preventDefault();
            viewState.tx = tStartTx + dx;
            viewState.mode = 'custom';
            applyTransform(false);
          }
        } else {
          if (!tMoved && Math.hypot(dx, dy) > 5) {
            tMoved = true;
            viewport.classList.add('is-panning');
          }
          if (tMoved) {
            if (e.cancelable) e.preventDefault();
            viewState.tx = tStartTx + dx;
            viewState.ty = tStartTy + dy;
            viewState.mode = 'custom';
            applyTransform(false);
          }
        }
      }
    }, { passive: false });

    const endTouch = e => {
      if (e.touches.length === 2) {
        const m = touchMetrics(e.touches);
        touchMode = 'pinch';
        touchAxis = null;
        pinchPrevDist = m.dist;
        pinchPrevMidX = m.midX;
        pinchPrevMidY = m.midY;
      } else if (e.touches.length === 1) {
        const t = e.touches[0];
        touchMode = 'pan';
        touchAxis = null;
        tStartX = t.clientX;
        tStartY = t.clientY;
        tStartTx = viewState.tx;
        tStartTy = viewState.ty;
      } else {
        if (tMoved) suppressClickUntil = performance.now() + 220;
        touchMode = 'none';
        touchAxis = null;
        tMoved = false;
        viewport.classList.remove('is-panning');
      }
    };
    viewport.addEventListener('touchend', endTouch, { passive: false });
    viewport.addEventListener('touchcancel', endTouch, { passive: false });

    // 드래그·핀치 직후 의도치 않은 노드 클릭 차단
    viewport.addEventListener('click', e => {
      if (performance.now() < suppressClickUntil) {
        e.stopPropagation();
        e.preventDefault();
      }
    }, true);

    // 더블클릭: Fit ↔ 100% 토글
    viewport.addEventListener('dblclick', e => {
      if (interactiveSelector && e.target.closest(interactiveSelector)) return;
      const rect = viewport.getBoundingClientRect();
      const fx = e.clientX - rect.left;
      const fy = e.clientY - rect.top;
      if (viewState.mode === 'fit' || Math.abs(viewState.scale - 1) > 0.08) zoomToActual(fx, fy, true);
      else fitToViewport(true);
    });

    // 키보드 접근성 (포커스 시 +/-/0/F/1/방향키)
    viewport.addEventListener('keydown', e => {
      if (isImeComposing(e)) return;
      const vw = viewport.clientWidth, vh = viewport.clientHeight;
      if (e.key === '+' || e.key === '=') { e.preventDefault(); e.stopPropagation(); zoomAt(viewState.scale * 1.25, vw / 2, vh / 2, true); }
      else if (e.key === '-' || e.key === '_') { e.preventDefault(); e.stopPropagation(); zoomAt(viewState.scale / 1.25, vw / 2, vh / 2, true); }
      else if (e.key === '0' || e.key === 'f' || e.key === 'F') { e.preventDefault(); e.stopPropagation(); fitToViewport(true); }
      else if (e.key === '1') { e.preventDefault(); e.stopPropagation(); zoomToActual(null, null, true); }
      else if (e.key === 'ArrowLeft') { e.preventDefault(); e.stopPropagation(); viewState.tx += 48; viewState.mode = 'custom'; applyTransform(true); }
      else if (e.key === 'ArrowRight') { e.preventDefault(); e.stopPropagation(); viewState.tx -= 48; viewState.mode = 'custom'; applyTransform(true); }
      else if (e.key === 'ArrowUp') { e.preventDefault(); e.stopPropagation(); viewState.ty += 48; viewState.mode = 'custom'; applyTransform(true); }
      else if (e.key === 'ArrowDown') { e.preventDefault(); e.stopPropagation(); viewState.ty -= 48; viewState.mode = 'custom'; applyTransform(true); }
    });

    // 초기 맞춤(Fit) + 컨테이너 리사이즈 대응
    const syncLayout = () => {
      if (!viewport.isConnected) return;
      if (viewState.mode === 'fit') fitToViewport(false);
      else applyTransform(false);
    };
    requestAnimationFrame(syncLayout);
    let ro = null;
    if (typeof ResizeObserver !== 'undefined') {
      ro = new ResizeObserver(() => syncLayout());
      ro.observe(viewport);
    }

    state._panZoomCleanups.push(() => {
      if (ro) { ro.disconnect(); ro = null; }
      window.removeEventListener('pointermove', onWinPointerMove);
      window.removeEventListener('pointerup', onWinPointerUp);
      window.removeEventListener('pointercancel', onWinPointerUp);
    });
  }

  let _focusRestoreDepth = 0;

  function isFocusableVisibleForRestore(el) {
    if (!el || !el.isConnected || el.disabled || el.hidden) return false;
    if (el.getAttribute && el.getAttribute('aria-hidden') === 'true') return false;
    if (el.closest && el.closest('[hidden]')) return false;
    if (typeof el.getClientRects === 'function' && el.getClientRects().length === 0) return false;
    return typeof el.focus === 'function';
  }

  function captureFocusSnapshot(root) {
    if (!root || typeof document === 'undefined') return null;
    if (typeof isAnyModalOrOverlayOpen === 'function' && isAnyModalOrOverlayOpen()) return null;
    const ae = document.activeElement;
    if (!ae || ae === document.body || ae === document.documentElement) return null;
    if (typeof root.contains !== 'function' || !root.contains(ae)) return null;

    const getAttr = (node, name) => (node && node.getAttribute ? (node.getAttribute(name) || '') : '');
    const rowCandidates = [
      { sel: '[data-inbox-key]', keyAttr: 'data-inbox-key' },
      { sel: '[data-hm-key]', keyAttr: 'data-hm-key' },
      { sel: '.hm-inbox-item', keyAttr: 'data-hm-key' },
      { sel: '[data-room-thread]', keyAttr: 'data-room-thread' },
      { sel: '[data-wbs-row]', keyAttr: 'data-id' },
      { sel: '[data-task-id]', keyAttr: 'data-task-id' }
    ];
    let rowSelector = '';
    let rowKey = '';
    let rowKeyAttr = '';
    let rowIndex = -1;
    for (const cand of rowCandidates) {
      const row = ae.closest ? ae.closest(cand.sel) : null;
      if (row && root.contains(row)) {
        const rows = Array.from(root.querySelectorAll(cand.sel)).filter(r => !r.hidden);
        const idx = rows.indexOf(row);
        if (idx >= 0) {
          rowSelector = cand.sel;
          rowKeyAttr = cand.keyAttr;
          rowKey = getAttr(row, cand.keyAttr) || getAttr(row, 'data-inbox-key') || getAttr(row, 'data-hm-key');
          rowIndex = idx;
          break;
        }
      }
    }

    const actAttr = ae.hasAttribute && ae.hasAttribute('data-action')
      ? 'data-action'
      : (ae.hasAttribute && ae.hasAttribute('data-hm-act') ? 'data-hm-act' : '');
    const actVal = actAttr ? getAttr(ae, actAttr) : '';

    let selection = null;
    const tag = String(ae.tagName || '').toUpperCase();
    if (tag === 'INPUT' || tag === 'TEXTAREA') {
      try {
        if (typeof ae.selectionStart === 'number' && typeof ae.selectionEnd === 'number') {
          selection = {
            start: ae.selectionStart,
            end: ae.selectionEnd,
            direction: ae.selectionDirection || 'none'
          };
        }
      } catch {}
    }

    return {
      tag,
      type: tag === 'INPUT' ? String(ae.type || '').toLowerCase() : '',
      id: ae.id || '',
      ref: getAttr(ae, 'data-ref'),
      actAttr,
      actVal,
      inboxKey: getAttr(ae, 'data-inbox-key'),
      hmKey: getAttr(ae, 'data-hm-key'),
      taskId: getAttr(ae, 'data-task-id'),
      cirPick: getAttr(ae, 'data-cir-pick'),
      roomThread: getAttr(ae, 'data-room-thread'),
      wbsRow: getAttr(ae, 'data-wbs-row'),
      dataId: getAttr(ae, 'data-id'),
      testid: getAttr(ae, 'data-testid'),
      ariaLabel: getAttr(ae, 'aria-label'),
      thMode: getAttr(ae, 'data-thmode'),
      rowSelector,
      rowKeyAttr,
      rowKey,
      rowIndex,
      selection
    };
  }

  function restoreFocusSnapshot(root, snap) {
    if (!root || !snap || typeof document === 'undefined') return;
    if (typeof isAnyModalOrOverlayOpen === 'function' && isAnyModalOrOverlayOpen()) return;
    const curAe = document.activeElement;
    if (curAe && curAe !== document.body && curAe !== document.documentElement && !root.contains(curAe)) {
      return;
    }

    const pick = sel => {
      if (!sel) return null;
      let hit = null;
      try { hit = root.querySelector(sel); } catch { return null; }
      return isFocusableVisibleForRestore(hit) ? hit : null;
    };

    const actPart = (snap.actAttr && snap.actVal) ? `[${snap.actAttr}="${cssEsc(snap.actVal)}"]` : '';
    let target = null;

    if (snap.id) target = pick(`#${cssEsc(snap.id)}`);
    if (!target && snap.thMode) target = pick(`[data-thmode="${cssEsc(snap.thMode)}"]`);
    if (!target && snap.rowKey && snap.rowKeyAttr) {
      const rowScope = `[${snap.rowKeyAttr}="${cssEsc(snap.rowKey)}"]`;
      if (snap.ref) target = pick(`${rowScope} [data-ref="${cssEsc(snap.ref)}"]`);
      if (!target && actPart) target = pick(`${rowScope} ${actPart}`);
      if (!target && snap.ariaLabel) target = pick(`${rowScope} ${snap.tag.toLowerCase()}[aria-label="${cssEsc(snap.ariaLabel)}"]`);
      if (!target) target = pick(rowScope);
    }
    if (!target && snap.ref && actPart) target = pick(`[data-ref="${cssEsc(snap.ref)}"]${actPart}`);
    if (!target && snap.inboxKey && actPart) target = pick(`[data-inbox-key="${cssEsc(snap.inboxKey)}"]${actPart}`);
    if (!target && snap.hmKey && actPart) target = pick(`[data-hm-key="${cssEsc(snap.hmKey)}"]${actPart}`);
    if (!target && snap.taskId && actPart) target = pick(`[data-task-id="${cssEsc(snap.taskId)}"]${actPart}`);
    if (!target && snap.taskId && snap.cirPick) target = pick(`[data-task-id="${cssEsc(snap.taskId)}"][data-cir-pick="${cssEsc(snap.cirPick)}"]`);
    if (!target && snap.taskId && snap.ref) target = pick(`[data-task-id="${cssEsc(snap.taskId)}"][data-ref="${cssEsc(snap.ref)}"]`);
    if (!target && snap.wbsRow && snap.dataId) target = pick(`[data-wbs-row="${cssEsc(snap.wbsRow)}"][data-id="${cssEsc(snap.dataId)}"]`);
    if (!target && snap.roomThread) target = pick(`[data-room-thread="${cssEsc(snap.roomThread)}"]`);
    if (!target && snap.ref) target = pick(`[data-ref="${cssEsc(snap.ref)}"]`);
    if (!target && snap.taskId) target = pick(`[data-task-id="${cssEsc(snap.taskId)}"]`);
    if (!target && snap.testid) target = pick(`[data-testid="${cssEsc(snap.testid)}"]`);
    if (!target && snap.ariaLabel) target = pick(`${snap.tag.toLowerCase()}[aria-label="${cssEsc(snap.ariaLabel)}"]`);

    if (!target && snap.rowSelector && snap.rowIndex >= 0) {
      let rows = [];
      try { rows = Array.from(root.querySelectorAll(snap.rowSelector)).filter(r => !r.hidden); } catch { rows = []; }
      if (rows.length > 0) {
        const fallbackRow = rows[Math.min(snap.rowIndex, rows.length - 1)];
        if (actPart) {
          try {
            const actBtn = fallbackRow.querySelector(actPart);
            if (isFocusableVisibleForRestore(actBtn)) target = actBtn;
          } catch {}
        }
        if (!target) {
          const firstCtrl = fallbackRow.querySelector('button:not([disabled]):not([hidden]), a[href], input:not([disabled]):not([hidden]), select:not([disabled]):not([hidden]), textarea:not([disabled]):not([hidden]), [tabindex]:not([tabindex="-1"])');
          if (isFocusableVisibleForRestore(firstCtrl)) target = firstCtrl;
        }
        if (!target && isFocusableVisibleForRestore(fallbackRow)) target = fallbackRow;
      }
    }

    if (!target) return;
    try { target.focus({ preventScroll: true }); }
    catch { try { target.focus(); } catch {} }

    if (
      snap.selection
      && (target.tagName === 'INPUT' || target.tagName === 'TEXTAREA')
      && String(target.tagName).toUpperCase() === snap.tag
      && (snap.tag !== 'INPUT' || String(target.type || '').toLowerCase() === snap.type)
      && typeof target.setSelectionRange === 'function'
    ) {
      try {
        const len = String(target.value || '').length;
        const s = Math.min(Math.max(0, snap.selection.start), len);
        const e = Math.min(Math.max(0, snap.selection.end), len);
        target.setSelectionRange(s, e, snap.selection.direction || 'none');
      } catch {}
    }
  }

  function renderPreservingScroll(el, renderFn, opts = {}) {
    if (!el || typeof renderFn !== 'function') return;
    const isOuter = _focusRestoreDepth === 0;
    const prevY = el.scrollTop;
    const focusSnap = (isOuter && !opts.skipFocusRestore && !opts.resetTop)
      ? captureFocusSnapshot(el)
      : null;
    _focusRestoreDepth += 1;
    try {
      renderFn();
    } finally {
      _focusRestoreDepth = Math.max(0, _focusRestoreDepth - 1);
    }
    if (opts.resetTop) {
      el.scrollTop = 0;
    } else if (typeof opts.restoreY === 'number') {
      el.scrollTop = opts.restoreY;
    } else {
      el.scrollTop = prevY;
    }
    if (focusSnap) restoreFocusSnapshot(el, focusSnap);
  }

  function renderMainView() {
    closeCalMorePopover();
    flushPanZoomCleanups();
    const el = document.getElementById('mainView');
    const prevY = el ? el.scrollTop : 0;
    const curTab = state.tab;
    const sameTab = state._lastScrollTab === curTab;
    const focusSnap = (el && sameTab) ? captureFocusSnapshot(el) : null;
    _focusRestoreDepth += 1;
    try {
      // MOB3-R06..R09: 현재 뷰 마킹 (모바일 전용 밀도 CSS 스코핑 · 데스크톱 무영향)
      if (el) el.dataset.view = curTab;
      if (curTab === 'portfolio') {
        renderPortfolioView(el);
        syncHomeTitleForProject();
      }
      else if (curTab === 'wbs') renderWbsView(el);
      else if (curTab === 'tasks') renderTasksView(el);
      else if (curTab === 'areas') renderAreasView(el);
      else if (curTab === 'inflight') renderInflightView(el);
      else if (curTab === 'threads') renderThreadsView(el);
      else if (curTab === 'devices') renderDevicesView(el);
      renderMobActiveFilterBanner(el);
      if (el) {
        if (sameTab) el.scrollTop = prevY;
        else el.scrollTop = 0;
      }
      state._lastScrollTab = curTab;
    } finally {
      _focusRestoreDepth = Math.max(0, _focusRestoreDepth - 1);
    }
    if (el && focusSnap && _focusRestoreDepth === 0) {
      restoreFocusSnapshot(el, focusSnap);
    }
  }
