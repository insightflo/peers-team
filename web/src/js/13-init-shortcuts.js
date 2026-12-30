
  const IS_MAC = /Mac|iPhone|iPad|iPod/i.test(navigator.platform || navigator.userAgent || '');
  const MOD_KEY_LABEL = IS_MAC ? '⌘K' : 'Ctrl+K';

  function openShortcutCheatsheet() {
    const body = `
      <div class="shortcut-grid">
        <div class="shortcut-sec">
          <h4>전역 내비게이션</h4>
          <div class="shortcut-row"><span>글로벌 커맨드 팔레트</span><span class="shortcut-keys"><span class="kbd-cap">${esc(MOD_KEY_LABEL)}</span></span></div>
          <div class="shortcut-row"><span>빠른 필터 검색창 포커스</span><span class="shortcut-keys"><span class="kbd-cap">/</span></span></div>
          <div class="shortcut-row"><span>단축키 치트시트 열기</span><span class="shortcut-keys"><span class="kbd-cap">?</span></span></div>
          <div class="shortcut-row"><span>모달·팔레트·선택 닫기</span><span class="shortcut-keys"><span class="kbd-cap">Esc</span></span></div>
        </div>
        <div class="shortcut-sec">
          <h4>탭 코드 점프 (G → 숫자)</h4>
          <div class="shortcut-row"><span>0 홈 · 1 목표·일정</span><span class="shortcut-keys"><span class="kbd-cap">G</span><span class="kbd-cap">0</span> / <span class="kbd-cap">1</span></span></div>
          <div class="shortcut-row"><span>2 할일 · 3 결정</span><span class="shortcut-keys"><span class="kbd-cap">G</span><span class="kbd-cap">2</span> / <span class="kbd-cap">3</span></span></div>
          <div class="shortcut-row"><span>4 팀</span><span class="shortcut-keys"><span class="kbd-cap">G</span><span class="kbd-cap">4</span></span></div>
        </div>
        <div class="shortcut-sec">
          <h4>빠른 생성 액션</h4>
          <div class="shortcut-row"><span>새 할일 만들기</span><span class="shortcut-keys"><span class="kbd-cap">C</span></span></div>
          <div class="shortcut-row"><span>새 결정 열기</span><span class="shortcut-keys"><span class="kbd-cap">N</span></span></div>
          <div class="shortcut-row"><span>새 목표 등록</span><span class="shortcut-keys"><span class="kbd-cap">M</span></span></div>
          <div class="shortcut-row"><span>새 컴퓨터 / 무설치 MCP 연결</span><span class="shortcut-keys"><span class="kbd-cap">D</span></span></div>
        </div>
        <div class="shortcut-sec">
          <h4>리스트·보드 탐색</h4>
          <div class="shortcut-row"><span>다음 항목 커서 이동</span><span class="shortcut-keys"><span class="kbd-cap">J</span></span></div>
          <div class="shortcut-row"><span>이전 항목 커서 이동</span><span class="shortcut-keys"><span class="kbd-cap">K</span></span></div>
          <div class="shortcut-row"><span>선택 항목 인스펙터 열기</span><span class="shortcut-keys"><span class="kbd-cap">Enter</span></span></div>
          <div class="shortcut-row"><span>시작하기 홈 단계 이동</span><span class="shortcut-keys"><span class="kbd-cap">1</span>-<span class="kbd-cap">5</span></span></div>
        </div>
      </div>
      <div style="margin-top:10px;padding-top:10px;border-top:1px solid var(--border);display:flex;align-items:center;justify-content:space-between;gap:8px;flex-wrap:wrap">
        <span class="muted" style="font-size:11.5px">5분 빠른 시작, MCP 비교표, 핵심 용어, 실시간 자가 진단을 인앱에서 바로 확인할 수 있습니다.</span>
        <div style="display:flex;align-items:center;gap:6px;flex-wrap:wrap">
          <button type="button" class="btn sm ghost" id="btnShortcutResetPrefs" title="저장된 화면 설정을 처음대로 되돌립니다">화면 설정 초기화</button>
          <button type="button" class="btn sm primary" id="btnShortcutOpenGuide">${f4Icon('book', 13)} 인앱 매뉴얼 · 자가 진단 열기</button>
        </div>
      </div>`;
    openModal('도움말과 단축키', body, async () => { closeModal(); });
    const subBtn = document.getElementById('btnSubmitModal');
    if (subBtn) subBtn.textContent = '확인';
    document.getElementById('btnShortcutOpenGuide')?.addEventListener('click', () => {
      closeModal(true);
      openGuideModal('quickstart');
    });
    document.getElementById('btnShortcutResetPrefs')?.addEventListener('click', () => {
      if (typeof window.__ptResetUiPrefs === 'function' && window.__ptResetUiPrefs()) {
        closeModal(true);
      }
    });
  }

  function init() {
    // v0.2.8: 단일 내비게이션 위임 핸들러 ([data-ref] / [data-list])
    document.addEventListener('click', e => {
      if (e.defaultPrevented) return;
      const refEl = e.target && e.target.closest ? e.target.closest('[data-ref]') : null;
      if (refEl) {
        if (refEl.getAttribute('aria-disabled') === 'true' || refEl.dataset.noref === 'zero' || refEl.disabled) return;
        const raw = String(refEl.getAttribute('data-ref') || '').trim();
        const colonIdx = raw.indexOf(':');
        if (colonIdx <= 0) return;
        const kind = raw.slice(0, colonIdx).trim();
        const id = raw.slice(colonIdx + 1).trim();
        if (!kind || !id) return;
        e.preventDefault();
        e.stopPropagation();
        openRef({ kind, id });
        return;
      }
      const listEl = e.target && e.target.closest ? e.target.closest('[data-list]') : null;
      if (listEl) {
        if (listEl.getAttribute('aria-disabled') === 'true' || listEl.dataset.noref === 'zero' || listEl.disabled) return;
        const kind = String(listEl.getAttribute('data-list') || '').trim();
        if (!kind) return;
        const filter = parseRefFilter(listEl.getAttribute('data-filter'));
        e.preventDefault();
        e.stopPropagation();
        openList({ kind, filter });
      }
    });

    // 상단 폴더 탭
    document.querySelectorAll('.folder-tab[data-tab]').forEach(b => {
      b.addEventListener('click', () => {
        switchTab(b.dataset.tab);
      });
    });
    document.addEventListener('click', e => {
      const workBtn = e.target.closest('[data-work-subtab]');
      if (!workBtn) return;
      e.preventDefault();
      const target = workBtn.dataset.workSubtab;
      if (target === 'calendar') {
        state.wbsViewMode = 'calendar';
        state.mobWbsPane = 'calendar';
        switchTab('wbs');
      } else if (target === 'wbs') {
        state.wbsViewMode = 'gantt';
        state.mobWbsPane = 'tree';
        switchTab('wbs');
      } else if (target === 'areas') {
        openList({ kind: 'area', filter: state.projectId ? { project: state.projectId } : {} });
      } else if (target === 'inflight') {
        openList({ kind: 'pr', filter: state.projectId ? { project: state.projectId } : {} });
      } else {
        switchTab(target);
      }
    });
    document.getElementById('btnToggleSidebarTop')?.addEventListener('click', () => {
      setLayoutMode(state.layoutMode === 'full' ? 'rail' : 'full');
    });
    document.querySelectorAll('#layoutModeSwitch button').forEach(b => {
      b.addEventListener('click', () => setLayoutMode(b.dataset.layout));
    });
    document.getElementById('btnToggleInspTop')?.addEventListener('click', () => setDesktopInspOpen(!state.desktopInspOpen));
    document.getElementById('btnToggleInspMenu')?.addEventListener('click', () => setDesktopInspOpen(!state.desktopInspOpen));
    document.getElementById('btnCloseInspDesk')?.addEventListener('click', () => setDesktopInspOpen(false));
    document.getElementById('btnToggleSidebarMenu')?.addEventListener('click', () => setLayoutMode(state.layoutMode === 'full' ? 'rail' : 'full'));
    setLayoutMode(state.layoutMode);
    setDesktopInspOpen(false);

    // 상단 컨트롤
    document.getElementById('globalProjectSel').addEventListener('change', async e => {
      if (e.target.value === '__toggle_archived__') {
        e.target.value = state.projectId || '';
        await setIncludeArchived(!state.includeArchived);
        return;
      }
      state.projectId = e.target.value;
      state.milestoneId = '';
      await refreshAll();
    });
    document.getElementById('globalMilestoneSel').addEventListener('change', async e => {
      const mid = e.target.value;
      state.milestoneId = mid;
      if (mid && state.tab === 'wbs') {
        state.wbsCollapsed.delete(`M:${mid}`);
        state.wbsQuickFilter = 'all';
      }
      await refreshAll();
      if (mid && state.tab === 'wbs') {
        const ms = (state.wbs?.milestones || []).find(m => m.milestone_id === mid)
          || (state.overview?.milestones || []).find(m => m.milestone_id === mid);
        if (ms) {
          openMilestoneInspector(ms);
          renderMainView();
          const escMid = (typeof CSS !== 'undefined' && typeof CSS.escape === 'function') ? CSS.escape(mid) : mid.replace(/["\\]/g, '\\$&');
          requestAnimationFrame(() => {
            const row = document.querySelector(`#mainView [data-wbs-row="ms"][data-id="${escMid}"]`);
            if (row) {
              try { row.scrollIntoView({ behavior: 'smooth', block: 'center', inline: 'nearest' }); } catch {}
              row.classList.remove('side-focus-pulse');
              void row.offsetWidth;
              row.classList.add('side-focus-pulse');
              setTimeout(() => row.classList.remove('side-focus-pulse'), 1500);
            }
          });
        }
      }
    });
    document.getElementById('btnNewProjectTop').addEventListener('click', () => openProjectModal(null));
    document.getElementById('btnEditProjectTop').addEventListener('click', () => {
      const pid = activeProjectIdFallback();
      const p = state.projects.find(x => x.project_id === pid);
      if (p) openProjectModal(p);
    });
    document.addEventListener('click', e => {
      document.querySelectorAll('#topUtilMenu[open],.w2-member-menu[open]').forEach(d => {
        if (!d.contains(e.target) || e.target.closest('button')) d.removeAttribute('open');
      });
    });
  document.getElementById('btnPeerMap').addEventListener('click', () => switchTab('devices'));
    document.getElementById('btnRetryApi')?.addEventListener('click', async () => {
      connectSse();
      await refreshAll();
    });
    document.getElementById('topAlertChip').addEventListener('click', () => {
      openList({ kind: 'decision', filter: { view: 'inbox', ...(state.projectId ? { project: state.projectId } : {}) } });
    });
    document.getElementById('btnRefreshAll').addEventListener('click', refreshAll);
    document.getElementById('btnResetDemo').addEventListener('click', async () => {
      const a = state.auth || {};
      const isLocalDemo = (!a.auth_mode || a.auth_mode === 'none') && (location.hostname === '127.0.0.1' || location.hostname === 'localhost');
      if (!isLocalDemo) {
        toast('프로덕션 환경에서는 데모 초기화를 사용할 수 없습니다.', 'err');
        return;
      }
      if (!confirm('데모 시드 데이터를 초기화하시겠습니까?')) return;
      await api('/api/dev/reset-seed', { method: 'POST', body: '{}' });
      toast('시드 데이터가 초기화되었습니다.', 'ok');
      await refreshAll();
    });

    // [9-04] 통합 찾기 팔레트 (클릭/포커스/'/'/Ctrl+K 모두 단일 #cmdBackdrop 사용)
    const sInp = document.getElementById('globalSearchInput');
    const sClr = document.getElementById('btnClearSearch');
    const sKbd = document.getElementById('searchKbdHint');
    let suppressSearchFocusOpenUntil = 0;
    if (sInp) {
      sInp.setAttribute('aria-haspopup', 'dialog');
      sInp.setAttribute('aria-controls', 'cmdBackdrop');
      sInp.placeholder = '검색 (할일·목표·결정·사람)...';
      sInp.addEventListener('click', () => {
        openCommandPalette(sInp.value || state.search || '');
      });
      sInp.addEventListener('focus', () => {
        if (Date.now() < suppressSearchFocusOpenUntil) return;
        openCommandPalette(sInp.value || state.search || '');
      });
      sInp.addEventListener('input', () => {
        const val = sInp.value;
        state.search = '';
        syncSearchInputUi();
        openCommandPalette(val);
      });
    }
    sClr?.addEventListener('click', () => {
      state.search = '';
      syncSearchInputUi();
      syncUrlHashState();
      renderMainView();
    });
    // UIX-R01: 글로벌 커맨드 팔레트 · 키보드 퍼스트 내비게이션
    if (sKbd) {
      sKbd.textContent = MOD_KEY_LABEL;
      sKbd.title = `커맨드 팔레트 열기 (${MOD_KEY_LABEL})`;
    }

    const CMD_RECENT_KEY = 'pt.cmd.recent';
    const TAB_ORDER = ['portfolio', 'wbs', 'tasks', 'threads', 'devices'];
    let cmdItems = [];
    let cmdActiveIdx = 0;
    let cmdPrevFocus = null;
    let chordWaiting = false;
    let chordTimer = null;
    let kbdCursorIdx = -1;

    function loadRecentCmds() {
      try {
        const arr = JSON.parse(localStorage.getItem(CMD_RECENT_KEY) || '[]');
        return Array.isArray(arr) ? arr.slice(0, 8) : [];
      } catch { return []; }
    }
    function saveRecentCmd(id) {
      try {
        const prev = loadRecentCmds().filter(x => x !== id);
        prev.unshift(id);
        localStorage.setItem(CMD_RECENT_KEY, JSON.stringify(prev.slice(0, 8)));
      } catch {}
    }

    function fuzzyScore(query, text) {
      const q = query.trim().toLowerCase();
      if (!q) return 1;
      const t = String(text || '').toLowerCase();
      if (!t) return 0;
      const idx = t.indexOf(q);
      if (idx === 0) return 120;
      if (idx > 0) return 90 - Math.min(idx, 40);
      let qi = 0, streak = 0, score = 0;
      for (let ti = 0; ti < t.length && qi < q.length; ti++) {
        if (t[ti] === q[qi]) {
          qi++;
          streak++;
          score += 10 + streak * 4;
        } else {
          streak = 0;
        }
      }
      return qi === q.length ? score : 0;
    }

    function cmdIconHtml(icon) {
      const raw = String(icon || '').trim();
      if (!raw) return '';
      if (/^<svg[\s>]/i.test(raw)) return raw;
      const known = new Set(['alert', 'eye', 'eyeOff', 'rocket', 'box', 'check', 'target', 'shield', 'link', 'chat', 'plug', 'folder', 'phone', 'lock', 'book', 'bolt', 'bell', 'stethoscope', 'clipboard', 'radio', 'pin', 'clock', 'user', 'gear', 'search', 'sparkle', 'warn', 'globe', 'laptop', 'network', 'flag', 'calendar', 'layers', 'branch', 'trash', 'sun', 'moon', 'apple', 'linux', 'windows', 'handshake', 'barrier', 'edit', 'megaphone', 'party', 'snooze', 'file', 'info']);
      return known.has(raw) ? f4Icon(raw, 14) : esc(raw);
    }

    function buildCommandPaletteCatalog() {
      const catalog = [];
      // 1. 빠른 실행 액션
      catalog.push(
        { id: 'act:new-task', group: '빠른 실행', icon: 'clipboard', title: '새 할일 과제 만들기', sub: '할일 생성 모달 열기', kbd: 'C', run: () => openAddTaskModal(null) },
        { id: 'act:new-thread', group: '빠른 실행', icon: 'chat', title: '새 결정·논의 스레드 열기', sub: '논의 스레드 생성 모달', kbd: 'N', run: () => openAddThreadModal() },
        { id: 'act:new-ms', group: '빠른 실행', icon: 'flag', title: '새 마일스톤 등록', sub: '마일스톤 생성 모달', kbd: 'M', run: () => openAddMilestoneModal() },
        { id: 'act:new-proj', group: '빠른 실행', icon: 'folder', title: '새 프로젝트 등록', sub: '저장소 연동 프로젝트 추가', kbd: '', run: () => openProjectModal(null) },
        { id: 'act:refresh', group: '빠른 실행', icon: 'radio', title: '전체 데이터 새로고침', sub: 'teamd API 최신 상태 동기화', kbd: '', run: () => refreshAll() },
        { id: 'act:shortcuts', group: '빠른 실행', icon: 'info', title: '키보드 단축키 치트시트 보기', sub: '전역·뷰별 단축키 안내', kbd: '?', run: () => openShortcutCheatsheet() }
      );
      // 1b. 도움말 · 온보딩 · 자가 진단 (ONB-R07/R09)
      catalog.push(
        { id: 'act:onboarding', group: '도움말 · 온보딩 · 자가 진단', icon: 'sparkle', title: '시작하기 / 온보딩 홈 열기', sub: '역할 위저드 · 준비 상태 · 5단계 체크리스트', kbd: '', run: () => openOnboardingHome() },
        { id: 'act:guide-quick', group: '도움말 · 온보딩 · 자가 진단', icon: 'book', title: '인앱 빠른 매뉴얼 (5분 시작)', sub: '5분 빠른 시작 · MCP 비교표 · 핵심 용어 · 자가 진단', kbd: '', run: () => openGuideModal('quickstart') },
        { id: 'act:guide-doctor', group: '도움말 · 온보딩 · 자가 진단', icon: 'stethoscope', title: '자가 진단 Doctor 실행', sub: 'API/SSE/인증/릴레이/장치 7종 점검 및 마스킹 리포트 복사', kbd: '', run: () => openGuideModal('doctor') },
        { id: 'act:add-dev', group: '도움말 · 온보딩 · 자가 진단', icon: 'plug', title: '새 에이전트 MCP 연결', sub: '5종 무설치 MCP 프리셋 · 실시간 연결 점검 · 리포터 온보딩', kbd: 'D', run: () => openAddDeviceModal() },
        { id: 'act:device-access', group: '도움말 · 온보딩 · 자가 진단', icon: 'lock', title: '기기 로그인 · QR 페어링', sub: '1회용 QR·코드 발급 · 로그인된 기기 관리 · 로그인 필수 설정', kbd: '', run: () => openDeviceAccessModal() },
        { id: 'act:guide-glossary', group: '도움말 · 온보딩 · 자가 진단', icon: 'book', title: '핵심 용어 사전', sub: '영역 · 리스 · 증빙 · ADR · 승인 필수 변경 · E2EE 릴레이 · Outbox', kbd: '', run: () => openGuideModal('glossary') }
      );
      if (typeof window.__ptExtraCommands === 'function') {
        try { catalog.push(...window.__ptExtraCommands()); } catch {}
      }
      // 2. 상단 5개 탭 이동 + 보조 목록
      TAB_ORDER.forEach((tabKey, idx) => {
        const meta = TAB_META[tabKey];
        catalog.push({
          id: `tab:${tabKey}`,
          group: '뷰 이동',
          icon: meta.num,
          title: `${meta.label} 탭으로 이동`,
          sub: `G → ${idx}`,
          kbd: `G ${idx}`,
          run: () => switchTab(tabKey),
        });
      });
      catalog.push(
        {
          id: 'list:pr',
          group: '뷰 이동',
          icon: 'rocket',
          title: 'PR 모두 보기',
          sub: 'PR·배포 파이프라인 전체 목록',
          kbd: '',
          run: () => openList({ kind: 'pr' }),
        },
        {
          id: 'list:area',
          group: '뷰 이동',
          icon: 'branch',
          title: '영역 모두 보기',
          sub: '영역·브랜치 경계 및 승인 전체 목록',
          kbd: '',
          run: () => openList({ kind: 'area' }),
        }
      );
      // 3. 프로젝트
      (state.projects || []).forEach(p => {
        catalog.push({
          id: `proj:${p.project_id}`,
          group: '프로젝트',
          icon: 'folder',
          title: p.name || p.project_id,
          sub: `${p.repo || ''} · 완료 ${p.summary?.task_done || 0}/${p.summary?.task_total || 0}`,
          kbd: '',
          run: async () => {
            state.projectId = p.project_id;
            state.milestoneId = '';
            await switchTab('wbs');
            await refreshAll();
          },
        });
      });
      // 4. 할일
      (state.tasks || []).slice(0, 80).forEach(tk => {
        catalog.push({
          id: `task:${tk.task_id}`,
          group: '할일',
          icon: tk.status === 'blocked' ? 'warn' : 'check',
          title: tk.title || fmtHumanId(tk.task_id, 'task'),
          sub: `${fmtHumanId(tk.task_id, 'task')} · ${taskStatusKo(tk.status)}${tk.area_name ? ' · ' + tk.area_name : ''}`,
          kbd: '',
          run: () => openRef({ kind: 'task', id: tk.task_id }),
        });
      });
      // 4b. 목표 (마일스톤)
      const msSeen = new Set();
      [...(state.milestones || []), ...((state.overview && state.overview.milestones) || []), ...((state.wbs && state.wbs.milestones) || [])].forEach(ms => {
        const mid = ms && ms.milestone_id ? String(ms.milestone_id) : '';
        if (!mid || msSeen.has(mid)) return;
        msSeen.add(mid);
        const prog = typeof fmtMilestoneProgressLabel === 'function' ? fmtMilestoneProgressLabel(ms) : '';
        catalog.push({
          id: `ms:${mid}`,
          group: '목표',
          icon: 'target',
          title: ms.title || fmtHumanId(mid, 'milestone'),
          sub: `${fmtHumanId(mid, 'milestone')}${prog ? ' · ' + prog : ''}`,
          kbd: '',
          run: () => openRef({ kind: 'milestone', id: mid }),
        });
      });
      // 5. 결정
      (state.threads || []).slice(0, 50).forEach(th => {
        catalog.push({
          id: `thread:${th.thread_id}`,
          group: '결정',
          icon: 'chat',
          title: th.title || fmtHumanId(th.thread_id, 'thread'),
          sub: `${th.kind || 'discussion'} · ${th.status === 'needs_human' ? '답변 필요' : th.status === 'resolved' ? '완료' : '진행 중'}`,
          kbd: '',
          run: () => openRef({ kind: 'decision', id: th.thread_id }),
        });
      });
      // 5b. 사람 (팀원 · 참여자)
      const personSeen = new Set();
      const pushPerson = (pid, name, sub) => {
        const id = String(pid || '').trim();
        if (!id || personSeen.has(id)) return;
        personSeen.add(id);
        catalog.push({
          id: `person:${id}`,
          group: '사람',
          icon: 'user',
          title: String(name || id).trim(),
          sub: String(sub || '').trim(),
          kbd: '',
          run: () => openRef({ kind: 'person', id }),
        });
      };
      pushPerson('owner', '대표', '소유자');
      (Array.isArray(state.people) ? state.people : []).forEach(p => {
        if (!p || String(p.status || '').toLowerCase() === 'removed') return;
        pushPerson(p.person_id || p.id, p.display_name || p.name, p.role === 'owner' ? '소유자' : '사람');
      });
      (Array.isArray(state.devices) ? state.devices : []).forEach(dv => {
        (dv.members || []).forEach(m => {
          if (m && m.peer_id) pushPerson(m.peer_id, m.display_name || m.peer_id, `${humanRoleLabel(m.role)}${dv.display_name ? ' · ' + dv.display_name : ''}`);
        });
      });
      // 6. 영역
      (state.areas || []).slice(0, 40).forEach(ar => {
        catalog.push({
          id: `area:${ar.area_id}`,
          group: '영역·브랜치',
          icon: 'branch',
          title: ar.name || ar.area_id,
          sub: `${ar.branch || '-'} · ${ar.approved_by ? '승인됨' : '미승인'}`,
          kbd: '',
          run: () => openRef({ kind: 'area', id: ar.area_id }),
        });
      });
      // 7. 장치
      (state.devices || []).slice(0, 40).forEach(dv => {
        catalog.push({
          id: `dev:${dv.host_id}`,
          group: '팀원·장치',
          icon: 'laptop',
          title: dv.display_name || dv.host_id,
          sub: `${dv.host_id} · ${dv.status}`,
          kbd: '',
          run: async () => {
            if (state.tab !== 'devices') await switchTab('devices');
            openDeviceInspector(dv);
          },
        });
      });
      return catalog;
    }

    // [9-04] 찾기 결과 순서 고정: 할일 → 목표 → 결정 → 사람 → (영역·프로젝트·장치·명령)
    const CMD_SEARCH_GROUP_ORDER = [
      '할일',
      '목표',
      '결정',
      '사람',
      '영역·브랜치',
      '프로젝트',
      '팀원·장치',
      '뷰 이동',
      '빠른 실행',
      '도움말 · 온보딩 · 자가 진단'
    ];
    const CMD_GROUP_RANK = new Map(CMD_SEARCH_GROUP_ORDER.map((g, idx) => [g, idx]));

    function renderCommandPaletteList(query) {
      const listEl = document.getElementById('cmdList');
      const inpEl = document.getElementById('cmdInput');
      const cntEl = document.getElementById('cmdMatchCount');
      const catalog = buildCommandPaletteCatalog();
      const q = (query || '').trim();
      let filtered = [];
      if (!q) {
        const recentIds = loadRecentCmds();
        const byId = new Map(catalog.map(c => [c.id, c]));
        const recents = recentIds.map(id => byId.get(id)).filter(Boolean).map(c => ({ ...c, group: '최근 사용' }));
        const seen = new Set(recents.map(c => c.id));
        const base = catalog.filter(c => !seen.has(c.id) && (c.group === '도움말 · 온보딩 · 자가 진단' || c.group === '빠른 실행' || c.group === '뷰 이동' || c.group === '프로젝트')).slice(0, 26);
        filtered = [...recents, ...base];
      } else {
        const scored = catalog
          .map(c => ({ item: c, score: Math.max(fuzzyScore(q, c.title), fuzzyScore(q, c.sub) * 0.85, fuzzyScore(q, c.group) * 0.5) }))
          .filter(x => x.score > 0);
        const byGroup = new Map();
        scored.forEach(entry => {
          const g = entry.item.group;
          if (!byGroup.has(g)) byGroup.set(g, []);
          byGroup.get(g).push(entry);
        });
        const orderedGroups = Array.from(byGroup.keys()).sort((a, b) => {
          const ra = CMD_GROUP_RANK.has(a) ? CMD_GROUP_RANK.get(a) : 99;
          const rb = CMD_GROUP_RANK.has(b) ? CMD_GROUP_RANK.get(b) : 99;
          return ra - rb;
        });
        orderedGroups.forEach(g => {
          const topInGroup = byGroup.get(g)
            .sort((a, b) => b.score - a.score)
            .slice(0, 8)
            .map(x => x.item);
          filtered.push(...topInGroup);
        });
        filtered = filtered.slice(0, 40);
      }
      cmdItems = filtered;
      if (cmdActiveIdx >= cmdItems.length) cmdActiveIdx = Math.max(0, cmdItems.length - 1);
      if (cntEl) cntEl.textContent = `${cmdItems.length}건`;
      if (!cmdItems.length) {
        listEl.innerHTML = `<div class="cmd-empty">“${esc(q)}”와 일치하는 명령·항목이 없습니다.</div>`;
        inpEl.setAttribute('aria-activedescendant', '');
        return;
      }
      let lastGroup = '';
      let html = '';
      cmdItems.forEach((item, i) => {
        if (item.group !== lastGroup) {
          lastGroup = item.group;
          html += `<div class="cmd-group-lbl">${esc(item.group)}</div>`;
        }
        const optId = `cmd-opt-${i}`;
        const sel = i === cmdActiveIdx;
        html += `
          <button type="button" class="cmd-opt" id="${optId}" role="option" aria-selected="${sel ? 'true' : 'false'}" data-cmd-idx="${i}">
            <span class="cmd-opt-main">
              <span class="cmd-opt-ico" aria-hidden="true">${cmdIconHtml(item.icon)}</span>
              <span class="cmd-opt-txt">
                <span class="cmd-opt-title">${esc(item.title)}</span>
                <span class="cmd-opt-sub">${esc(item.sub)}</span>
              </span>
            </span>
            <span class="cmd-opt-meta">${item.kbd ? `<span class="kbd-cap">${esc(item.kbd)}</span>` : ''}</span>
          </button>`;
      });
      listEl.innerHTML = html;
      inpEl.setAttribute('aria-activedescendant', `cmd-opt-${cmdActiveIdx}`);
      listEl.querySelectorAll('.cmd-opt').forEach(btn => {
        btn.addEventListener('click', () => executeCommandAt(Number(btn.dataset.cmdIdx)));
        btn.addEventListener('mouseenter', () => {
          cmdActiveIdx = Number(btn.dataset.cmdIdx);
          updateCmdSelectionHighlight();
        });
      });
    }

    function updateCmdSelectionHighlight() {
      const listEl = document.getElementById('cmdList');
      const inpEl = document.getElementById('cmdInput');
      listEl.querySelectorAll('.cmd-opt').forEach((el, idx) => {
        const isSel = idx === cmdActiveIdx;
        el.setAttribute('aria-selected', isSel ? 'true' : 'false');
        if (isSel) el.scrollIntoView({ block: 'nearest' });
      });
      if (cmdItems[cmdActiveIdx]) {
        inpEl.setAttribute('aria-activedescendant', `cmd-opt-${cmdActiveIdx}`);
      }
    }

    function openCommandPalette(initialQuery = '') {
      const mb = document.getElementById('modalBackdrop');
      if (mb && !mb.hidden && typeof state._modalBeforeClose === 'function') {
        let allow = true;
        try { allow = state._modalBeforeClose() !== false; } catch { allow = true; }
        if (!allow) return;
      }
      const bd = document.getElementById('cmdBackdrop');
      const inp = document.getElementById('cmdInput');
      if (!bd || !inp) return;
      const seed = typeof initialQuery === 'string' ? initialQuery : '';
      if (!bd.hidden) {
        if (seed && inp.value !== seed) {
          inp.value = seed;
          cmdActiveIdx = 0;
          renderCommandPaletteList(seed);
        }
        try { inp.focus(); } catch {}
        return;
      }
      cmdPrevFocus = document.activeElement;
      bd.hidden = false;
      inp.value = seed;
      cmdActiveIdx = 0;
      renderCommandPaletteList(seed);
      MobLayerStack.pushLayer('cmd', () => closeCommandPalette(true));
      try { inp.focus(); } catch {}
      requestAnimationFrame(() => inp.focus());
    }

    function closeCommandPalette(restoreFocus = true) {
      const bd = document.getElementById('cmdBackdrop');
      if (!bd || bd.hidden) return;
      bd.hidden = true;
      MobLayerStack.popLayer('cmd');
      if (restoreFocus && cmdPrevFocus && typeof cmdPrevFocus.focus === 'function') {
        if (cmdPrevFocus === sInp) suppressSearchFocusOpenUntil = Date.now() + 300;
        try { cmdPrevFocus.focus(); } catch {}
      }
    }

    async function executeCommandAt(idx) {
      const item = cmdItems[idx];
      if (!item) return;
      saveRecentCmd(item.id);
      closeCommandPalette(false);
      try { await item.run(); } catch (err) { toast(typeof humanErrorKo === 'function' ? humanErrorKo(err) : (err.message || '명령 실행 실패'), 'err'); }
    }

    function getNavigableMainItems() {
      const mv = document.getElementById('mainView');
      if (!mv) return [];
      const sels = [
        '[data-nav-row]',
        '.hm-inbox-row',
        '.hm-ms-row',
        '.hm-person-row',
        '.task-card',
        'tbody tr[data-task-id]',
        '.wbs-row',
        '.room-thread-row',
        '[data-room-thread]',
        '.dev-card-v2',
        '.dev-card',
        '.mob-dev-card',
        '.dev-item',
        '.uxi-member-card',
        '.uxi-person-card',
        '.member-row',
        '.person-row',
        '.pf-card',
        '.amos-card',
        '.area-card',
        'tbody tr[data-area-row]',
        'tbody tr[data-proj-row]',
        '.inf-item',
        '.pr-card'
      ];
      const joined = sels.join(',');
      return Array.from(mv.querySelectorAll(joined)).filter(el => {
        if (el.offsetParent === null) return false;
        const parentMatch = el.parentElement ? el.parentElement.closest(joined) : null;
        return !parentMatch || !mv.contains(parentMatch);
      });
    }

    function getNavRowFocusTarget(row) {
      if (!row) return null;
      if (row.matches('button:not([disabled]), a[href], [role="button"]')) return row;
      const primary = row.querySelector(
        'button.hm-inbox-title:not([disabled]), a.hm-inbox-title[href], ' +
        'button.hm-ms-title:not([disabled]), a.hm-ms-title[href], ' +
        'button.hm-person-name:not([disabled]), a.hm-person-name[href], ' +
        'button.pt-ref-title:not([disabled]), a.pt-ref-title[href], ' +
        'button.mob-dev-card-title:not([disabled]), ' +
        'button[data-room-thread]:not([disabled]), ' +
        'button.pf-card-title:not([disabled])'
      );
      if (primary && primary.offsetParent !== null) return primary;
      if (!row.hasAttribute('tabindex')) row.setAttribute('tabindex', '-1');
      return row;
    }

    function moveKbdListCursor(delta) {
      const items = getNavigableMainItems();
      if (!items.length) return;
      const activeRow = document.activeElement && document.activeElement.closest
        ? items.find(r => r === document.activeElement || r.contains(document.activeElement))
        : null;
      const prevSelectedIdx = items.findIndex(x => x.classList.contains('kbd-selected'));
      const curIdx = prevSelectedIdx >= 0 ? prevSelectedIdx : (activeRow ? items.indexOf(activeRow) : kbdCursorIdx);
      items.forEach(x => x.classList.remove('kbd-selected'));
      if (curIdx < 0 || curIdx >= items.length) {
        kbdCursorIdx = delta > 0 ? 0 : items.length - 1;
      } else {
        kbdCursorIdx = (curIdx + delta + items.length) % items.length;
      }
      const target = items[kbdCursorIdx];
      target.classList.add('kbd-selected');
      target.scrollIntoView({ block: 'nearest' });
      const focusEl = getNavRowFocusTarget(target);
      if (focusEl && typeof focusEl.focus === 'function') {
        try { focusEl.focus({ preventScroll: true }); }
        catch { try { focusEl.focus(); } catch {} }
      }
    }

    function shortcutKeyFromEvent(e) {
      if (!e) return '';
      const key = String(e.key || '');
      const code = String(e.code || '');
      if (code === 'Slash' && e.shiftKey) return '?';
      if (code === 'Slash' && !e.shiftKey && !/^[\x00-\x7f]$/.test(key)) return '/';
      if (code && !/^[\x00-\x7f]$/.test(key)) {
        const m = /^Key([A-Z])$/.exec(code);
        if (m) return m[1].toLowerCase();
        const dm = /^Digit([0-9])$/.exec(code);
        if (dm) return dm[1];
      }
      return key.length === 1 ? key.toLowerCase() : key;
    }

    function isEditableTarget(el) {
      if (!el) return false;
      const tag = (el.tagName || '').toLowerCase();
      return tag === 'input' || tag === 'textarea' || tag === 'select' || el.isContentEditable;
    }

    function clearChord() {
      chordWaiting = false;
      if (chordTimer) { clearTimeout(chordTimer); chordTimer = null; }
      const pill = document.getElementById('chordHintPill');
      if (pill) pill.hidden = true;
    }

    document.getElementById('searchKbdHint')?.addEventListener('click', openCommandPalette);
    document.getElementById('btnShortcutHelp')?.addEventListener('click', openShortcutCheatsheet);
    document.getElementById('cmdBackdrop')?.addEventListener('click', e => {
      if (e.target.id === 'cmdBackdrop') closeCommandPalette();
    });
    document.getElementById('cmdInput')?.addEventListener('input', e => {
      cmdActiveIdx = 0;
      renderCommandPaletteList(e.target.value);
    });
    document.getElementById('cmdInput')?.addEventListener('keydown', e => {
      if (isImeComposing(e)) return;
      if (e.key === 'ArrowDown') {
        e.preventDefault();
        if (cmdItems.length) { cmdActiveIdx = (cmdActiveIdx + 1) % cmdItems.length; updateCmdSelectionHighlight(); }
      } else if (e.key === 'ArrowUp') {
        e.preventDefault();
        if (cmdItems.length) { cmdActiveIdx = (cmdActiveIdx - 1 + cmdItems.length) % cmdItems.length; updateCmdSelectionHighlight(); }
      } else if (e.key === 'Enter') {
        e.preventDefault();
        executeCommandAt(cmdActiveIdx);
      } else if (e.key === 'Escape') {
        e.preventDefault();
        closeCommandPalette();
      }
    });

    window.addEventListener('keydown', e => {
      if (isImeComposing(e)) return;
      const authOv = document.getElementById('authOverlay');
      if (authOv && !authOv.hidden) return;
      const cmdBd = document.getElementById('cmdBackdrop');
      const mb = document.getElementById('modalBackdrop');

      const sk = shortcutKeyFromEvent(e);
      if ((e.ctrlKey || e.metaKey) && sk === 'k') {
        e.preventDefault();
        if (cmdBd && !cmdBd.hidden) {
          closeCommandPalette();
        } else if (mb && !mb.hidden && typeof state._modalBeforeClose === 'function') {
          let allow = true;
          try { allow = state._modalBeforeClose() !== false; } catch { allow = true; }
          if (allow) openCommandPalette();
        } else {
          openCommandPalette();
        }
        return;
      }

      if (e.key === 'Escape') {
        clearChord();
        const openUtilMenu = document.querySelector('#topUtilMenu[open]');
        if (openUtilMenu) {
          e.preventDefault();
          openUtilMenu.removeAttribute('open');
          openUtilMenu.querySelector('summary')?.focus();
          return;
        }
        if (MobLayerStack.hasOpenLayer()) {
          e.preventDefault();
          MobLayerStack.closeTopLayer();
          return;
        }
        if (document.getElementById('cirInlinePopover')) {
          e.preventDefault();
          closeCirInlinePopover();
          return;
        }
        if (document.getElementById('calMorePopover')) {
          e.preventDefault();
          closeCalMorePopover();
          return;
        }
        if (cmdBd && !cmdBd.hidden) { e.preventDefault(); closeCommandPalette(); return; }
        if (mb && !mb.hidden) { e.preventDefault(); closeModal(); return; }
        if (!isMobileViewport() && !isEditableTarget(document.activeElement) && !isAnyModalOrOverlayOpen()) {
          if (getPlnPeekMode() !== 'side') {
            e.preventDefault();
            setPlnPeekMode('side');
            return;
          }
          if (state.desktopInspOpen) {
            e.preventDefault();
            setDesktopInspOpen(false);
            return;
          }
        }
        if (state.selectedTasks && state.selectedTasks.size > 0) {
          state.selectedTasks.clear();
          if (state.tab === 'tasks') renderMainView();
          return;
        }
        const selEl = document.querySelector('.kbd-selected');
        if (selEl) { selEl.classList.remove('kbd-selected'); kbdCursorIdx = -1; return; }
        if (state.tab === 'portfolio' && document.getElementById('obDraftInput')) {
          state.onboardingOpen = false;
          try { localStorage.setItem('pt.onboarding.skipped', '1'); } catch {}
          renderMainView();
          return;
        }
        return;
      }

      if ((cmdBd && !cmdBd.hidden) || (mb && !mb.hidden)) return;
      if (e.ctrlKey || e.metaKey || e.altKey) return;
      if (isEditableTarget(document.activeElement)) return;

      const key = e.key;
      if (chordWaiting) {
        clearChord();
        const idx = Number(sk);
        if (sk >= '0' && sk <= '4' && TAB_ORDER[idx]) {
          e.preventDefault();
          kbdCursorIdx = -1;
          switchTab(TAB_ORDER[idx]);
          return;
        }
      }

      // ONB-R07: 시작하기 홈 키보드 1~5 단계 빠른 이동 (g+0~4 코드와 충돌 없음)
      if (state.tab === 'portfolio' && document.getElementById('obDraftInput') && sk >= '1' && sk <= '5') {
        const stepRow = document.querySelector(`[data-ob-step-num="${sk}"]`);
        if (stepRow) {
          e.preventDefault();
          const stepId = stepRow.dataset.obStep;
          state.obExpandedStep = stepId;
          const mv = document.getElementById('mainView');
          if (mv) {
            renderOnboardingHome(mv);
            requestAnimationFrame(() => {
              const target = mv.querySelector(`[data-ob-step="${stepId}"]`);
              if (target) { target.focus(); target.scrollIntoView({ block: 'nearest' }); }
            });
          }
          return;
        }
      }

      if (sk === '/') {
        e.preventDefault();
        openCommandPalette('');
        return;
      }
      if (sk === '?') {
        e.preventDefault();
        openShortcutCheatsheet();
        return;
      }
      const lower = sk;
      if (lower === 'g') {
        e.preventDefault();
        chordWaiting = true;
        const pill = document.getElementById('chordHintPill');
        if (pill) pill.hidden = false;
        chordTimer = setTimeout(clearChord, 1200);
        return;
      }
      if (lower === 'c') { e.preventDefault(); openAddTaskModal(null); return; }
      if (lower === 'n') { e.preventDefault(); openAddThreadModal(); return; }
      if (lower === 'm') { e.preventDefault(); openAddMilestoneModal(); return; }
      if (lower === 'd') { e.preventDefault(); openAddDeviceModal(); return; }
      if (lower === 'j' || lower === 'k') {
        e.preventDefault();
        const delta = lower === 'j' ? 1 : -1;
        if (state.tab === 'threads') {
          const btns = Array.from(document.querySelectorAll('#mainView [data-room-thread]')).filter(el => el.offsetParent !== null);
          if (btns.length) {
            const curIdx = btns.findIndex(b => b.dataset.roomThread === state.activeThreadId);
            const nextIdx = curIdx < 0 ? (delta > 0 ? 0 : btns.length - 1) : (curIdx + delta + btns.length) % btns.length;
            const target = btns[nextIdx];
            if (target) {
              target.scrollIntoView({ block: 'nearest' });
              try { target.focus({ preventScroll: true }); }
              catch { try { target.focus(); } catch {} }
              target.click();
              return;
            }
          }
        }
        moveKbdListCursor(delta);
        return;
      }
      if (state.tab === 'threads') {
        if (lower === 'p' && state.activeThreadId) {
          e.preventDefault();
          const on = saveThreadPin(state.activeThreadId);
          toast(on ? '현재 스레드 핀 고정됨' : '현재 스레드 핀 해제됨', 'ok');
          renderMainView();
          return;
        }
        if (lower === 'r') {
          const ri = document.getElementById('roomMsgInput');
          if (ri) { e.preventDefault(); ri.focus(); return; }
        }
      }
      if (state.tab === 'wbs' && state.wbsViewMode === 'gantt') {
        if (key === '+' || key === '=') {
          e.preventDefault();
          state.wbsZoom = state.wbsZoom === 'all' ? 'week' : 'day';
          renderMainView();
          return;
        }
        if (key === '-') {
          e.preventDefault();
          state.wbsZoom = state.wbsZoom === 'day' ? 'week' : 'all';
          renderMainView();
          return;
        }
        if (key === '0' || sk === '0') {
          e.preventDefault();
          state.wbsZoom = 'all';
          renderMainView();
          return;
        }
      }
      if (key === 'Enter') {
        const cur = document.querySelector('.kbd-selected');
        if (cur) {
          const focused = document.activeElement;
          if (focused && focused !== cur && cur.contains(focused) && focused.matches('button, a[href], [role="button"]')) {
            return;
          }
          e.preventDefault();
          const focusEl = getNavRowFocusTarget(cur);
          if (focusEl && focusEl !== cur) focusEl.click();
          else cur.click();
          return;
        }
      }
    });

    // 인스펙터
    document.querySelectorAll('#inspModeSwitch button').forEach(b => b.addEventListener('click', () => {
      document.querySelectorAll('#inspModeSwitch button').forEach(x => {
        const active = x === b;
        x.classList.toggle('active', active);
        x.setAttribute('aria-pressed', active ? 'true' : 'false');
      });
      if (b.dataset.inspMode === 'feed') {
        setDesktopInspOpen(true);
        renderFeedInspector();
      }
      else renderDefaultInspector();
    }));
    document.getElementById('btnClearInsp').addEventListener('click', renderDefaultInspector);
    document.getElementById('btnInspBack')?.addEventListener('click', navigateInspectorBack);
    document.getElementById('btnInspCopyId')?.addEventListener('click', async () => {
      const id = state.selected?.id;
      if (!id) return;
      try { await navigator.clipboard.writeText(String(id)); toast(`ID 복사됨: ${id}`, 'ok'); }
      catch { toast(String(id), 'info'); }
    });
    document.getElementById('btnInspCopyLink')?.addEventListener('click', async () => {
      syncUrlHashState();
      const href = location.href;
      try { await navigator.clipboard.writeText(href); toast('현재 뷰 딥링크가 복사되었습니다.', 'ok'); }
      catch { toast(href, 'info'); }
    });
    document.getElementById('inspQuickForm').addEventListener('submit', async e => {
      e.preventDefault();
      const inp = document.getElementById('inspQuickInput');
      const txt = inp.value.trim();
      if (!txt) return;
      if (state.selected?.type === 'thread') {
        await api(`/api/threads/${encodeURIComponent(state.selected.id)}/comments`, {
          method: 'POST', body: JSON.stringify({ author: 'human', body: txt })
        });
        inp.value = '';
        toast('코멘트가 등록되었습니다.', 'ok');
        await openThreadInspector(state.selected.id);
      } else {
        state.feedEvents.unshift({ at: Date.now(), kind: 'memo', msg: txt });
        inp.value = '';
        toast('메모가 피드에 기록되었습니다.', 'ok');
        if (state.inspMode === 'feed') renderFeedInspector();
        else updateTopChrome();
      }
    });

    // 모달
    document.getElementById('btnCloseModal').addEventListener('click', closeModal);
    document.getElementById('btnCancelModal').addEventListener('click', closeModal);
    document.getElementById('modalForm').addEventListener('submit', async e => {
      e.preventDefault();
      if (state.modalOnSubmit) {
        try { await state.modalOnSubmit(); } catch (err) { toast(typeof humanErrorKo === 'function' ? humanErrorKo(err) : err.message, 'err'); }
      }
    });

    // 인증 이벤트 (R09-10: 비밀번호 보기/숨기기 & CapsLock 경고)
    document.getElementById('authLoginForm')?.addEventListener('submit', submitPasswordLogin);
    document.getElementById('authPairForm')?.addEventListener('submit', submitAuthPairForm);
    document.getElementById('authPairCodeInput')?.addEventListener('input', e => {
      const v = normalizePairCode(e.target.value);
      if (e.target.value !== v) e.target.value = v;
      if (v) showPairError('');
    });
    const authPwInp = document.getElementById('authPassword');
    const authPwBtn = document.getElementById('btnToggleAuthPw');
    const authCaps = document.getElementById('authCapsWarn');
    if (authPwBtn && authPwInp) {
      authPwBtn.addEventListener('click', () => {
        const show = authPwInp.type === 'password';
        authPwInp.type = show ? 'text' : 'password';
        authPwBtn.textContent = show ? '숨김' : '보기';
        authPwBtn.setAttribute('aria-pressed', show ? 'true' : 'false');
      });
    }
    if (authPwInp && authCaps) {
      const checkCaps = ev => {
        if (typeof ev.getModifierState === 'function') authCaps.hidden = !ev.getModifierState('CapsLock');
      };
      authPwInp.addEventListener('keydown', checkCaps);
      authPwInp.addEventListener('keyup', checkCaps);
    }
    document.getElementById('btnCfRecheck')?.addEventListener('click', recheckCloudflareAuth);
    document.getElementById('btnOpenOtherDeviceTop')?.addEventListener('click', () => {
      const menu = document.getElementById('topUtilMenu');
      if (menu) menu.open = false;
      openDeviceAccessModal();
    });
    document.getElementById('btnAuthLogout')?.addEventListener('click', logoutAuth);

    // UIX-R02: 테마·밀도·인스펙터 리사이저·스크롤 탑·URL 해시 초기화
    function applyTheme(theme) {
      const t = theme === 'dark' ? 'dark' : 'light';
      document.documentElement.dataset.theme = t;
      const metaTc = document.getElementById('metaThemeColor');
      if (metaTc) metaTc.setAttribute('content', t === 'dark' ? '#101722' : '#fbfcfe');
      const btn = document.getElementById('btnThemeToggle');
      if (btn) {
        btn.innerHTML = t === 'dark'
          ? '<svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="12" cy="12" r="4"/><path d="M12 2v2M12 20v2M4.93 4.93l1.41 1.41M17.66 17.66l1.41 1.41M2 12h2M20 12h2M6.34 17.66l-1.41 1.41M19.07 4.93l-1.41 1.41"/></svg>'
          : '<svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M21 12.79A9 9 0 1 1 11.21 3 7 7 0 0 0 21 12.79z"/></svg>';
        btn.title = t === 'dark' ? '라이트 모드로 전환' : '다크 모드로 전환';
        btn.setAttribute('aria-label', t === 'dark' ? '라이트 모드로 전환' : '다크 모드로 전환');
        btn.setAttribute('aria-pressed', t === 'dark' ? 'true' : 'false');
      }
      const mobThemeVal = document.getElementById('mobMoreThemeVal');
      if (mobThemeVal) mobThemeVal.textContent = t === 'dark' ? '다크' : '라이트';
      try { localStorage.setItem('pt.theme', t); } catch {}
      if (state.overview || (state.projects && state.projects.length) || (state.devices && state.devices.length)) {
        renderMainView();
      }
    }
    function applyDensity(density) {
      const d = density === 'compact' ? 'compact' : 'comfort';
      document.documentElement.dataset.density = d;
      const btn = document.getElementById('btnDensityToggle');
      if (btn) {
        btn.textContent = d === 'compact' ? '표시 밀도: 고밀도' : '표시 밀도: 표준';
        btn.setAttribute('aria-pressed', d === 'compact' ? 'true' : 'false');
      }
      const mobDenVal = document.getElementById('mobMoreDensityVal');
      if (mobDenVal) mobDenVal.textContent = d === 'compact' ? '고밀도' : '표준';
      try { localStorage.setItem('pt.density', d); } catch {}
    }
    const initTheme = (() => {
      try {
        const saved = localStorage.getItem('pt.theme');
        if (saved === 'dark' || saved === 'light') return saved;
      } catch {}
      return window.matchMedia && window.matchMedia('(prefers-color-scheme: dark)').matches ? 'dark' : 'light';
    })();
    applyTheme(initTheme);
    applyDensity((() => { try { return localStorage.getItem('pt.density') || 'comfort'; } catch { return 'comfort'; } })());
    document.getElementById('btnThemeToggle')?.addEventListener('click', () => {
      applyTheme(document.documentElement.dataset.theme === 'dark' ? 'light' : 'dark');
    });
    document.getElementById('btnDensityToggle')?.addEventListener('click', () => {
      applyDensity(document.documentElement.dataset.density === 'compact' ? 'comfort' : 'compact');
    });

    // 인스펙터 폭 드래그 리사이즈
    const inspEl = document.getElementById('rightInspector');
    const resizerEl = document.getElementById('inspResizer');
    try {
      const savedW = Number(localStorage.getItem('pt.insp.width') || '0');
      if (savedW >= 280 && savedW <= 560 && inspEl) {
        inspEl.style.width = `${savedW}px`;
        if (resizerEl) resizerEl.setAttribute('aria-valuenow', String(savedW));
      }
    } catch {}
    if (resizerEl && inspEl) {
      let dragging = false, startX = 0, startW = 410;
      resizerEl.addEventListener('mousedown', e => {
        dragging = true; startX = e.clientX; startW = inspEl.getBoundingClientRect().width;
        resizerEl.classList.add('dragging'); document.body.classList.add('resizing-insp');
        e.preventDefault();
      });
      window.addEventListener('mousemove', e => {
        if (!dragging) return;
        const w = Math.max(280, Math.min(560, Math.round(startW + (startX - e.clientX))));
        inspEl.style.width = `${w}px`;
        resizerEl.setAttribute('aria-valuenow', String(w));
      });
      window.addEventListener('mouseup', () => {
        if (!dragging) return;
        dragging = false; resizerEl.classList.remove('dragging'); document.body.classList.remove('resizing-insp');
        const w = Math.round(inspEl.getBoundingClientRect().width);
        try { localStorage.setItem('pt.insp.width', String(w)); } catch {}
      });
      resizerEl.addEventListener('dblclick', () => {
        inspEl.style.width = '';
        resizerEl.setAttribute('aria-valuenow', '410');
        try { localStorage.removeItem('pt.insp.width'); } catch {}
        toast('인스펙터 너비가 기본값으로 복원되었습니다.', 'ok');
      });
      resizerEl.addEventListener('keydown', e => {
        if (isImeComposing(e)) return;
        const cur = Math.round(inspEl.getBoundingClientRect().width || 410);
        let next = null;
        if (e.key === 'ArrowLeft') next = Math.min(560, cur + 16);
        else if (e.key === 'ArrowRight') next = Math.max(280, cur - 16);
        else if (e.key === 'Home') next = 280;
        else if (e.key === 'End') next = 560;
        if (next !== null) {
          e.preventDefault();
          inspEl.style.width = `${next}px`;
          resizerEl.setAttribute('aria-valuenow', String(next));
          try { localStorage.setItem('pt.insp.width', String(next)); } catch {}
        }
      });
    }

    // 메인 뷰 스크롤 탑 플로팅 버튼 + 히스토리 스크롤 위치 저장
    const mvEl = document.getElementById('mainView');
    const scrollBtn = document.getElementById('btnScrollTop');
    if (mvEl && scrollBtn) {
      mvEl.addEventListener('scroll', () => {
        state._lastMainScrollAt = Date.now();
        scrollBtn.hidden = mvEl.scrollTop < 360;
        if (state._scrollSaveTimer) clearTimeout(state._scrollSaveTimer);
        state._scrollSaveTimer = setTimeout(() => {
          state._scrollSaveTimer = null;
          if (!state._handlingPopstate && !state._suppressHashSync) {
            saveCurrentHistoryScroll();
          }
        }, 150);
      }, { passive: true });
      scrollBtn.addEventListener('click', () => mvEl.scrollTo({ top: 0, behavior: 'smooth' }));
    }

    function resetAllUiPrefs() {
      if (!confirm('화면 설정을 처음대로 되돌릴까요?')) return false;
      Object.keys(localStorage).filter(k => k.startsWith('pt.')).forEach(k => localStorage.removeItem(k));
      state.onboardingOpen = false;
      state.obRole = 'solo';
      state.obExpandedStep = null;
      state.obStepGuideOpen = null;
      state.obDraftText = '';
      state.deviceTableOpen = false;
      state.topoPairLinks = true;
      state.topoBubbles = true;
      state.topoHideOffline = false;
      state._topoPrefsLoaded = false;
      state.topoZoom = 1;
      state.areaMapView = { mode: 'fit', scale: 1, tx: 0, ty: 0, graphKey: '' };
      state.gitGraphView = { mode: 'fit', scale: 1, tx: 0, ty: 0, graphKey: '' };
      state.topoView = { mode: 'fit', scale: 1, tx: 0, ty: 0, graphKey: '' };
      state.kanbanCollapsedCols?.clear();
      state.kanbanExpandedCols?.clear();
      state.pfExpandedTodos?.clear();
      state.selectedTasks?.clear();
      state.pfFilter = 'all';
      state.wbsQuickFilter = 'all';
      state.wbsCriticalOnly = false;
      state.areaFilter = 'all';
      state.infStageFilter = 'all';
      state.infOneWayOnly = false;
      state.roomCategory = 'all';
      state.roomKindFilter = 'all';
      state.wbsViewMode = 'gantt';
      state.mobWbsPane = 'tree';
      state.mobTaskSelectMode = false;
      state.mobQuickAddOpen = false;
      state.mobInspSnap = 'half';
      if (typeof setMobInspSnap === 'function') setMobInspSnap('half');
      state.mobAreaPane = 'cards';
      state.mobBaaldaTab = 'edit';
      state.mobTopoFullscreen = false;
      document.getElementById('topoBox')?.classList.remove('mob-fullscreen');
      MobLayerStack.popLayer('topofs');
      state.mobGitFullscreen = false;
      document.getElementById('gitGraphBox')?.classList.remove('mob-fullscreen');
      MobLayerStack.popLayer('gitfs');
      state.mobRoomPane = 'list';
      state._lastMobRoomPane = 'list';
      state._mobRoomListScrollY = 0;
      MobLayerStack.popLayer('room-detail');
      closeMobInboxSheet();
      hideMobReturnPill(true);
      MobLayerStack.syncChrome();
      state.mobQuadTab = 'immediate';
      state.mobHaptics = false;
      state.mobInstallDismissed = false;
      syncMobHapticsUi();
      syncMobInstallUi();
      setLayoutMode('full');
      applyTheme('light');
      applyDensity('comfort');
      if (inspEl) inspEl.style.width = '';
      if (resizerEl) resizerEl.setAttribute('aria-valuenow', '410');
      syncTabUi();
      updateBreadcrumb();
      renderSidebarTree();
      renderMainView();
      toast('UI 로컬 설정(pt.*) 및 온보딩 상태가 초기화되었습니다.', 'ok');
      return true;
    }
    window.__ptResetUiPrefs = resetAllUiPrefs;

    // 커맨드 팔레트 확장 명령 등록 (테마/밀도/UI 설정 초기화)
    window.__ptExtraCommands = () => [
      { id: 'act:theme', group: '빠른 실행', icon: '◐', title: '라이트 / 다크 테마 전환', sub: `현재: ${document.documentElement.dataset.theme || 'light'}`, kbd: '', run: () => applyTheme(document.documentElement.dataset.theme === 'dark' ? 'light' : 'dark') },
      { id: 'act:density', group: '빠른 실행', icon: '≡', title: '표시 밀도 전환 (표준 ↔ 고밀도)', sub: `현재: ${document.documentElement.dataset.density || 'comfort'}`, kbd: '', run: () => applyDensity(document.documentElement.dataset.density === 'compact' ? 'comfort' : 'compact') },
      { id: 'act:reset-prefs', group: '빠른 실행', icon: '↺', title: 'UI 클라이언트 설정(pt.*) 초기화', sub: '테마·밀도·저장 뷰·핀·WIP 로컬 설정 리셋', kbd: '', run: resetAllUiPrefs },
    ];

    window.addEventListener('popstate', async e => {
      if (location.hash.startsWith('#enroll=') || location.hash.startsWith('#pair=')) return;
      state._lastPopstateAt = Date.now();
      state._lastPopstateHash = location.hash;
      await restoreFromHistoryState(e.state);
    });

    window.addEventListener('hashchange', async () => {
      if (location.hash.startsWith('#enroll=') || location.hash.startsWith('#pair=')) return;
      if (state._handlingPopstate || (Date.now() - (state._lastPopstateAt || 0) < 120 && state._lastPopstateHash === location.hash)) return;
      await restoreFromHistoryState(null);
    });

    // UIX-R10: 폴더 탭 화살표/Home/End roving tabindex, 모달 포커스 트랩 & 하단 UI 설정 초기화
    const folderTabs = Array.from(document.querySelectorAll('.folder-tab[data-tab]'));
    const getVisibleFolderTabs = () => folderTabs.filter(t => !t.classList.contains('ft-work-hidden'));
    folderTabs.forEach(tab => {
      tab.addEventListener('keydown', e => {
        if (isImeComposing(e)) return;
        const visTabs = getVisibleFolderTabs();
        if (!visTabs.length) return;
        const curIdx = visTabs.indexOf(tab);
        let nextIdx = null;
        if (e.key === 'ArrowRight') nextIdx = curIdx >= 0 ? (curIdx + 1) % visTabs.length : 0;
        else if (e.key === 'ArrowLeft') nextIdx = curIdx >= 0 ? (curIdx - 1 + visTabs.length) % visTabs.length : visTabs.length - 1;
        else if (e.key === 'Home') nextIdx = 0;
        else if (e.key === 'End') nextIdx = visTabs.length - 1;
        if (nextIdx !== null) {
          e.preventDefault();
          const target = visTabs[nextIdx];
          target.focus();
          switchTab(target.dataset.tab);
        }
      });
    });

    function installFocusTrap(containerId) {
      const box = document.getElementById(containerId);
      if (!box) return;
      box.addEventListener('keydown', e => {
        if (isImeComposing(e)) return;
        if (e.key !== 'Tab') return;
        const isClosed = box.hidden
          || box.getAttribute('aria-hidden') === 'true'
          || (box.id === 'rightInspector' && (!isMobileViewport() || !box.classList.contains('mob-open')))
          || ((box.classList.contains('mob-drawer') || box.classList.contains('mob-sheet')) && !box.classList.contains('open'));
        if (isClosed) return;
        const focusables = Array.from(box.querySelectorAll('a[href],button:not([disabled]):not([hidden]),input:not([disabled]):not([hidden]),select:not([disabled]):not([hidden]),textarea:not([disabled]):not([hidden]),[tabindex]:not([tabindex="-1"])'))
          .filter(el => el.offsetParent !== null);
        if (!focusables.length) return;
        const first = focusables[0];
        const last = focusables[focusables.length - 1];
        if (e.shiftKey && document.activeElement === first) {
          e.preventDefault(); last.focus();
        } else if (!e.shiftKey && document.activeElement === last) {
          e.preventDefault(); first.focus();
        }
      });
    }
    installFocusTrap('modalBackdrop');
    installFocusTrap('cmdBackdrop');
    installFocusTrap('authOverlay');
    installFocusTrap('mobSidebarDrawer');
    installFocusTrap('mobMoreSheet');
    installFocusTrap('mobProjSheet');
    installFocusTrap('mobActionSheet');
    installFocusTrap('mobInboxSheet');
    installFocusTrap('rightInspector');

    document.getElementById('btnOpenOnboardingTop')?.addEventListener('click', () => openOnboardingHome());
    document.getElementById('btnOpenGuideModal')?.addEventListener('click', () => openGuideModal('quickstart'));
    document.getElementById('mainView')?.addEventListener('click', e => {
      const gBtn = e.target.closest('[data-open-guide]');
      if (gBtn) {
        e.preventDefault();
        openGuideModal(gBtn.dataset.openGuide || 'quickstart');
        return;
      }
      const actBtn = e.target.closest('[data-empty-act]');
      if (!actBtn) return;
      const act = actBtn.dataset.emptyAct;
      if (act === 'new-ms') openAddMilestoneModal();
      else if (act === 'new-task') openAddTaskModal(null);
      else if (act === 'new-area') openAddAreaModal();
      else if (act === 'new-thread') openAddThreadModal();
      else if (act === 'add-device') openAddDeviceModal();
      else if (act === 'go-tasks') switchTab('tasks');
    });

    // =========================================================
    // MOB Wave 1 이벤트 바인딩 (R01–R03)
    // =========================================================
    document.querySelectorAll('#mobBottomNav [data-mob-tab]').forEach(b => b.addEventListener('click', () => {
      closeMobMoreSheet();
      closeMobFabMenu();
      // MOB3-R02-4: 하단 탭 직접 탭 시 복귀 스택 초기화 및 복귀 필 숨김
      hideMobReturnPill(true);
      switchTab(b.dataset.mobTab);
    }));
    document.getElementById('btnMobMore')?.addEventListener('click', () => {
      const s = document.getElementById('mobMoreSheet');
      if (s && s.classList.contains('open')) closeMobMoreSheet();
      else openMobMoreSheet();
    });
    document.getElementById('btnMobDrawer')?.addEventListener('click', openMobDrawer);
    document.getElementById('btnMobDrawerClose')?.addEventListener('click', closeMobDrawer);
    document.getElementById('btnMobDrawerRefresh')?.addEventListener('click', () => { closeMobDrawer(); refreshAll(); });
    document.getElementById('btnMobProjSwitch')?.addEventListener('click', openMobProjSheet);
    document.getElementById('btnMobSearch')?.addEventListener('click', openCommandPalette);
    document.getElementById('btnMobAlert')?.addEventListener('click', () => {
      // MOB3-R02-2: 모바일 알림 벨 → 전용 통합 액션 센터(지금 처리할 일) 바텀시트
      if (isMobileViewport()) { openMobInboxSheet(); return; }
      renderFeedInspector();
      openMobInspectorSheet('half');
    });
    // MOB3-R02-4: 원탭 복귀 플로팅 필 — 클릭 시 이전 탭·스크롤 위치 복원
    document.getElementById('mobReturnPill')?.addEventListener('click', () => { mobReturnToPrevious(); });
    document.getElementById('btnMobReturnDismiss')?.addEventListener('click', () => {
      triggerMobHaptic();
      hideMobReturnPill(true);
    });
    document.getElementById('btnMobCmdCancel')?.addEventListener('click', () => closeCommandPalette(true));
    document.querySelectorAll('[data-mob-cmd-jump]').forEach(b => b.addEventListener('click', () => {
      const tgt = b.dataset.mobCmdJump;
      closeCommandPalette(false);
      if (tgt === 'onboarding') openOnboardingHome();
      else switchTab(tgt);
    }));
    document.getElementById('mobProjFilterInput')?.addEventListener('input', e => renderMobProjSheetList(e.target.value));
    document.getElementById('btnMobProjNew')?.addEventListener('click', () => { closeMobProjSheet(); openProjectModal(null); });

    document.getElementById('btnMobMoreOnboarding')?.addEventListener('click', () => { closeMobMoreSheet(); openOnboardingHome(); });
    document.getElementById('btnMobMoreGuide')?.addEventListener('click', () => { closeMobMoreSheet(); openGuideModal('quickstart'); });
    document.getElementById('btnMobMoreAccess')?.addEventListener('click', () => { closeMobMoreSheet(); openDeviceAccessModal(); });
    document.getElementById('btnMobMoreFeed')?.addEventListener('click', () => { closeMobMoreSheet(); renderFeedInspector(); openMobInspectorSheet('half'); });
    document.getElementById('btnMobMoreProjSwitch')?.addEventListener('click', () => { closeMobMoreSheet(); openMobProjSheet(); });
    document.getElementById('btnMobMoreSync')?.addEventListener('click', () => { closeMobMoreSheet(); refreshAll(); });
    document.getElementById('btnMobMoreTheme')?.addEventListener('click', () => { triggerMobHaptic(); applyTheme(document.documentElement.dataset.theme === 'dark' ? 'light' : 'dark'); });
    document.getElementById('btnMobMoreDensity')?.addEventListener('click', () => { triggerMobHaptic(); applyDensity(document.documentElement.dataset.density === 'compact' ? 'comfort' : 'compact'); });
    document.getElementById('btnMobMoreHaptics')?.addEventListener('click', () => {
      state.mobHaptics = !state.mobHaptics;
      try { localStorage.setItem('pt.mob.haptics', state.mobHaptics ? '1' : '0'); } catch {}
      syncMobHapticsUi();
      if (state.mobHaptics) triggerMobHaptic();
      toast(state.mobHaptics ? '터치 햅틱 피드백이 켜졌습니다.' : '터치 햅틱 피드백이 꺼졌습니다.', 'ok');
    });
    document.getElementById('btnMobInstallApp')?.addEventListener('click', async () => {
      const p = window.__ptInstallPrompt;
      if (!p) return;
      try { await p.prompt(); await p.userChoice; } catch {}
      window.__ptInstallPrompt = null;
      syncMobInstallUi();
    });
    document.getElementById('btnMobInstallDismiss')?.addEventListener('click', () => {
      state.mobInstallDismissed = true;
      try { localStorage.setItem('pt.mob.installDismissed', '1'); } catch {}
      syncMobInstallUi();
    });
    window.addEventListener('beforeinstallprompt', e => {
      e.preventDefault();
      window.__ptInstallPrompt = e;
      syncMobInstallUi();
    });
    window.addEventListener('appinstalled', () => {
      window.__ptInstallPrompt = null;
      syncMobInstallUi();
    });
    syncMobHapticsUi();
    syncMobInstallUi();
    document.getElementById('btnMobMoreReset')?.addEventListener('click', () => { closeMobMoreSheet(); resetAllUiPrefs(); });

    // R07-10: 코드 블록 원탭 복사 글로벌 위임 (스레드·증빙·인스펙터 공용)
    document.addEventListener('click', async e => {
      const btn = e.target.closest('[data-mob-copy-code]');
      if (!btn) return;
      e.stopPropagation();
      const txt = btn.dataset.mobCopyCode || '';
      try {
        await navigator.clipboard.writeText(txt);
        const orig = btn.textContent;
        btn.textContent = '✓ 복사됨';
        triggerMobHaptic();
        toast('코드가 클립보드에 복사되었습니다.', 'ok');
        setTimeout(() => { btn.textContent = orig; }, 1600);
      } catch {
        toast('복사 권한이 없어 직접 선택해 복사하세요.', 'info');
      }
    });

    document.querySelectorAll('[data-close-sheet]').forEach(b => b.addEventListener('click', () => {
      const id = b.dataset.closeSheet;
      if (id === 'mobMoreSheet') closeMobMoreSheet();
      else if (id === 'mobProjSheet') closeMobProjSheet();
      else if (id === 'mobActionSheet') closeMobActionSheet();
      else if (id === 'mobInboxSheet') closeMobInboxSheet();
    }));

    document.getElementById('mobBackdrop')?.addEventListener('click', () => MobLayerStack.closeTopLayer());
    document.getElementById('mobSheetBackdrop')?.addEventListener('click', () => MobLayerStack.closeTopLayer());
    document.getElementById('modalBackdrop')?.addEventListener('click', e => {
      if (e.target.id === 'modalBackdrop') closeModal(false);
    });

    // R03-04: 모바일 FAB & 스피드 다이얼 (키보드 화살표 탐색 + 포커스 복구)
    document.getElementById('mobFab')?.addEventListener('click', toggleMobFabMenu);
    document.getElementById('mobFabMenu')?.addEventListener('keydown', e => {
      if (isImeComposing(e)) return;
      const menu = e.currentTarget;
      const items = Array.from(menu.querySelectorAll('.mob-fab-item')).filter(el => !el.disabled && el.offsetParent !== null);
      if (!items.length) return;
      const idx = items.indexOf(document.activeElement);
      if (e.key === 'ArrowDown') {
        e.preventDefault();
        items[(idx + 1 + items.length) % items.length].focus();
      } else if (e.key === 'ArrowUp') {
        e.preventDefault();
        items[(idx - 1 + items.length) % items.length].focus();
      } else if (e.key === 'Home') {
        e.preventDefault();
        items[0].focus();
      } else if (e.key === 'End') {
        e.preventDefault();
        items[items.length - 1].focus();
      } else if (e.key === 'Escape') {
        e.preventDefault();
        e.stopPropagation();
        closeMobFabMenu({ restoreFocus: true });
      }
    });
    document.querySelectorAll('[data-mob-fab-act]').forEach(b => b.addEventListener('click', () => {
      const act = b.dataset.mobFabAct;
      closeMobFabMenu({ restoreFocus: false });
      if (act === 'task') openAddTaskModal(null);
      else if (act === 'thread') openAddThreadModal();
      else if (act === 'device') openAddDeviceModal();
      else if (act === 'project') openProjectModal(null);
    }));

    // R02-02..05: 모바일 인스펙터 바텀 시트 버튼 & 드래그 스냅/플링
    document.getElementById('btnMobCloseInsp')?.addEventListener('click', closeMobInspectorSheet);
    document.getElementById('btnMobInspBack')?.addEventListener('click', () => {
      if (state.inspHistory && state.inspHistory.length > 0) navigateInspectorBack();
      else closeMobInspectorSheet();
    });
    document.getElementById('btnMobInspSnap')?.addEventListener('click', () => {
      const cur = MOB_SNAP_ORDER.indexOf(state.mobInspSnap || 'half');
      setMobInspSnap(MOB_SNAP_ORDER[(cur + 1) % MOB_SNAP_ORDER.length]);
    });
    const mobInspEl = document.getElementById('rightInspector');
    const mobInspGrabber = document.getElementById('mobInspGrabber');
    const mobInspTop = mobInspEl?.querySelector('.insp-top');
    const mobInspBody = document.getElementById('inspBody');
    installMobSheetDrag(mobInspEl, mobInspGrabber, { bodyEl: mobInspBody, onDismiss: closeMobInspectorSheet, isInspector: true });
    if (mobInspTop) installMobSheetDrag(mobInspEl, mobInspTop, { onDismiss: closeMobInspectorSheet, isInspector: true });

    // 기타 바텀 시트 & 모달/팔레트 그래버 드래그 닫기
    installMobSheetDrag(document.getElementById('mobMoreSheet'), document.querySelector('[data-sheet-grabber="mobMoreSheet"]'), { onDismiss: closeMobMoreSheet });
    installMobSheetDrag(document.getElementById('mobProjSheet'), document.querySelector('[data-sheet-grabber="mobProjSheet"]'), { onDismiss: closeMobProjSheet });
    installMobSheetDrag(document.getElementById('mobActionSheet'), document.querySelector('[data-sheet-grabber="mobActionSheet"]'), { onDismiss: closeMobActionSheet });
    installMobSheetDrag(document.getElementById('mobInboxSheet'), document.querySelector('[data-sheet-grabber="mobInboxSheet"]'), { onDismiss: closeMobInboxSheet });
    installMobSheetDrag(document.querySelector('#modalBackdrop .modal-card'), document.getElementById('mobModalGrabber'), { onDismiss: () => closeModal(false) });
    installMobSheetDrag(document.querySelector('#cmdBackdrop .cmd-dialog'), document.getElementById('mobCmdGrabber'), { onDismiss: () => closeCommandPalette(true) });

    // R01-06 / R09-07: 좌측 드로어 왼쪽 스와이프 닫기 (rAF 스로틀)
    const mobDrawerEl = document.getElementById('mobSidebarDrawer');
    if (mobDrawerEl) {
      let drX = 0, drY = 0, drDx = 0, drActive = false, drRaf = 0;
      mobDrawerEl.addEventListener('touchstart', ev => {
        if (!ev.touches || ev.touches.length !== 1) return;
        drX = ev.touches[0].clientX; drY = ev.touches[0].clientY; drDx = 0; drActive = true;
      }, { passive: true });
      mobDrawerEl.addEventListener('touchmove', ev => {
        if (!drActive || !ev.touches || ev.touches.length !== 1) return;
        const dx = ev.touches[0].clientX - drX;
        const dy = ev.touches[0].clientY - drY;
        if (dx < -10 && Math.abs(dx) > Math.abs(dy)) {
          drDx = dx;
          if (!drRaf) {
            drRaf = requestAnimationFrame(() => {
              drRaf = 0;
              mobDrawerEl.style.transform = `translateX(${Math.max(-320, drDx)}px)`;
            });
          }
        }
      }, { passive: true });
      mobDrawerEl.addEventListener('touchend', () => {
        if (!drActive) return;
        drActive = false;
        if (drRaf) { cancelAnimationFrame(drRaf); drRaf = 0; }
        mobDrawerEl.style.transform = '';
        if (drDx < -64) closeMobDrawer();
      }, { passive: true });
      mobDrawerEl.addEventListener('touchcancel', () => {
        if (!drActive) return;
        drActive = false;
        drDx = 0;
        if (drRaf) { cancelAnimationFrame(drRaf); drRaf = 0; }
        mobDrawerEl.style.transform = '';
      }, { passive: true });
    }

    // R01-09: visualViewport OSK 트래커 & 입력 포커스 자동 스크롤
    if (window.visualViewport) {
      const updateVvk = () => {
        const vv = window.visualViewport;
        const kb = Math.max(0, Math.round(window.innerHeight - vv.height - vv.offsetTop));
        document.documentElement.style.setProperty('--vvk-h', `${kb}px`);
      };
      window.visualViewport.addEventListener('resize', updateVvk, { passive: true });
      window.visualViewport.addEventListener('scroll', updateVvk, { passive: true });
    }
    document.addEventListener('focusin', ev => {
      if (!isMobileViewport()) return;
      const t = ev.target;
      if (t && (t.tagName === 'INPUT' || t.tagName === 'TEXTAREA' || t.tagName === 'SELECT') && t.closest('.modal-card, .mob-sheet, .inspector, .cmd-dialog')) {
        setTimeout(() => { try { t.scrollIntoView({ block: 'nearest', behavior: 'smooth' }); } catch {} }, 180);
      }
    });

    // R02-09 / R09-07: 메인 뷰 Pull-to-Refresh (rAF 스로틀 + SVG/시트/칸반 간섭 차단)
    const ptrPill = document.getElementById('mobPtrPill');
    if (mvEl && ptrPill) {
      let ptrActive = false, ptrStartY = 0, ptrStartX = 0, ptrPull = 0, ptrBusy = false, ptrRaf = 0;
      mvEl.addEventListener('touchstart', ev => {
        if (!isMobileViewport() || ptrBusy || MobLayerStack.hasOpenLayer()) return;
        if (mvEl.scrollTop > 0 || !ev.touches || ev.touches.length !== 1) return;
        if (ev.target.closest('.svg-pz-viewport, .gantt-bar, .mob-scroll-strip')) return;
        ptrActive = true;
        ptrStartY = ev.touches[0].clientY;
        ptrStartX = ev.touches[0].clientX;
        ptrPull = 0;
      }, { passive: true });
      mvEl.addEventListener('touchmove', ev => {
        if (!ptrActive || !ev.touches || ev.touches.length !== 1) return;
        const dy = ev.touches[0].clientY - ptrStartY;
        const dx = ev.touches[0].clientX - ptrStartX;
        if (dy <= 0 || Math.abs(dx) > dy) {
          ptrPull = 0;
          if (!ptrRaf) {
            ptrRaf = requestAnimationFrame(() => {
              ptrRaf = 0;
              ptrPill.classList.remove('visible');
              ptrPill.style.transform = 'translate(-50%,-160%)';
            });
          }
          return;
        }
        ptrPull = Math.min(96, dy * 0.55);
        if (!ptrRaf) {
          ptrRaf = requestAnimationFrame(() => {
            ptrRaf = 0;
            ptrPill.classList.add('visible');
            ptrPill.style.transform = `translate(-50%, ${Math.round(ptrPull - 24)}px)`;
            ptrPill.textContent = ptrPull >= 64 ? '↻ 놓으면 새로고침' : '↓ 당겨서 새로고침';
          });
        }
      }, { passive: true });
      mvEl.addEventListener('touchend', async () => {
        if (!ptrActive) return;
        ptrActive = false;
        if (ptrRaf) { cancelAnimationFrame(ptrRaf); ptrRaf = 0; }
        if (ptrPull >= 64) {
          ptrBusy = true;
          ptrPill.textContent = '↻ 새로고침 중...';
          ptrPill.style.transform = 'translate(-50%, 6px)';
          try { await refreshAll(); } finally {
            ptrBusy = false;
            ptrPill.classList.remove('visible');
            ptrPill.style.transform = 'translate(-50%,-160%)';
          }
        } else {
          ptrPill.classList.remove('visible');
          ptrPill.style.transform = 'translate(-50%,-160%)';
        }
      }, { passive: true });
      mvEl.addEventListener('touchcancel', () => {
        if (!ptrActive) return;
        ptrActive = false;
        ptrPull = 0;
        if (ptrRaf) { cancelAnimationFrame(ptrRaf); ptrRaf = 0; }
        ptrPill.classList.remove('visible');
        ptrPill.style.transform = 'translate(-50%,-160%)';
      }, { passive: true });
    }

    // R09-10: 반응형 브레이크포인트(820px) 전환 시 모바일 시트·드로어·스크롤락·inline transform 자동 정리
    const cleanupMobileOverlaysForDesktop = () => {
      if (isMobileViewport()) return;
      if (state.mobTopoFullscreen) {
        state.mobTopoFullscreen = false;
        document.getElementById('topoBox')?.classList.remove('mob-fullscreen');
      }
      MobLayerStack.popLayer('topofs');
      if (state.mobGitFullscreen) {
        state.mobGitFullscreen = false;
        document.getElementById('gitGraphBox')?.classList.remove('mob-fullscreen');
      }
      MobLayerStack.popLayer('gitfs');
      if (state.mobRoomPane === 'detail') {
        state.mobRoomPane = 'list';
      }
      state._lastMobRoomPane = 'list';
      state._mobRoomListScrollY = 0;
      MobLayerStack.popLayer('room-detail');
      closeMobDrawer();
      closeMobMoreSheet();
      closeMobProjSheet();
      closeMobActionSheet();
      closeMobInboxSheet();
      closeMobFabMenu({ restoreFocus: false });
      closeMobInspectorSheet();
      hideMobReturnPill(true);
      MobLayerStack.syncChrome();
      document.body.classList.remove('mob-scroll-lock');
      ['mobSidebarDrawer', 'mobMoreSheet', 'mobProjSheet', 'mobActionSheet', 'mobInboxSheet', 'rightInspector'].forEach(id => {
        const el = document.getElementById(id);
        if (el) el.style.transform = '';
      });
      const mCard = document.querySelector('#modalBackdrop .modal-card');
      if (mCard) mCard.style.transform = '';
      const cDlg = document.querySelector('#cmdBackdrop .cmd-dialog');
      if (cDlg) cDlg.style.transform = '';
    };
    const mobMq = window.matchMedia ? window.matchMedia(MOB_MEDIA_QUERY) : null;
    if (mobMq) {
      if (typeof mobMq.addEventListener === 'function') {
        mobMq.addEventListener('change', e => { if (!e.matches) cleanupMobileOverlaysForDesktop(); });
      } else if (typeof mobMq.addListener === 'function') {
        mobMq.addListener(e => { if (!e.matches) cleanupMobileOverlaysForDesktop(); });
      }
    }
    window.addEventListener('resize', () => {
      if (!isMobileViewport() && (MobLayerStack.hasOpenLayer() || document.body.classList.contains('mob-scroll-lock'))) {
        cleanupMobileOverlaysForDesktop();
      }
    }, { passive: true });

    window.addEventListener('hashchange', async () => {
      const code = consumePairFragment();
      if (!code) return;
      state.pendingPairCode = code;
      const pairRes = await exchangePendingPairCode();
      const ok = await checkAuth();
      updateAuthUi();
      if (ok) {
        hideAuthOverlay();
        toast(pairRes && pairRes.ok ? '기기가 안전하게 로그인되었습니다.' : (pairRes?.message || '로그인 완료'), pairRes?.ok ? 'ok' : 'err');
        await refreshAll();
        connectSse();
      } else {
        showAuthOverlay();
        if (pairRes && !pairRes.ok) {
          showPairError(pairRes.message, pairRes.code);
          document.getElementById('authPairSec')?.scrollIntoView({ block: 'nearest' });
        }
      }
    });

    state.pendingEnroll = consumeEnrollFragment();
    state.pendingPairCode = state.pendingEnroll ? null : consumePairFragment();
    if (!state.pendingEnroll && !state.pendingPairCode) hydrateStateFromUrlHash();
    startWakeWatch();
    syncTabUi();
    // #pair= 가 있을 때만 /api/access/exchange 를 호출한다 (없으면 /api/access/* 부팅 호출 0건)
    Promise.resolve(state.pendingPairCode ? exchangePendingPairCode() : null).then(pairRes => checkAuth().then(async ok => {
      updateAuthUi();
      if (ok) {
        hideAuthOverlay();
        if (pairRes) toast(pairRes.ok ? '기기가 안전하게 로그인되었습니다.' : pairRes.message, pairRes.ok ? 'ok' : 'err');
        await refreshAll();
        if (state._pendingRef && state._pendingRef.kind && state._pendingRef.id) {
          const bootRef = state._pendingRef;
          state._pendingRef = null;
          await openRef(bootRef, { historyMode: 'replace' });
        } else {
          syncUrlHashState({ mode: 'replace', scrollTop: 0 });
        }
        connectSse();
        await applyPendingEnroll();
      } else {
        showAuthOverlay();
        if (pairRes && !pairRes.ok) {
          showPairError(pairRes.message, pairRes.code);
          document.getElementById('authPairSec')?.scrollIntoView({ block: 'nearest' });
          document.getElementById('authPairCodeInput')?.focus();
        }
      }
    }));
  }

  init();
})();
