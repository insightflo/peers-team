
  // =========================================================
  // MOB Wave 1 (Rounds 1–3): Layer Stack, Sheets, Drawer, OSK, PTR
  // =========================================================
  const MOB_MEDIA_QUERY = '(max-width: 820px), (max-height: 480px) and (orientation: landscape)';
  function isMobileViewport() {
    return Boolean(window.matchMedia && window.matchMedia(MOB_MEDIA_QUERY).matches);
  }

  // R09-09: 선택적 터치 햅틱 피드백 (pt.mob.haptics 동의 + 지원 기기 한정)
  function triggerMobHaptic() {
    if (!state.mobHaptics || !isMobileViewport()) return;
    try { if (navigator && typeof navigator.vibrate === 'function') navigator.vibrate(8); } catch {}
  }

  function syncMobHapticsUi() {
    const btn = document.getElementById('btnMobMoreHaptics');
    const val = document.getElementById('mobMoreHapticsVal');
    if (btn) btn.setAttribute('aria-pressed', state.mobHaptics ? 'true' : 'false');
    if (val) {
      val.textContent = state.mobHaptics ? '켜짐' : '꺼짐';
      val.className = `badge ${state.mobHaptics ? 'ok' : ''}`;
    }
  }

  // R09-04: PWA 설치 / iOS 홈 화면 추가 안내 상태 동기화
  function isIosSafariLike() {
    const ua = String(navigator.userAgent || '');
    return /iPhone|iPad|iPod/i.test(ua) && !window.navigator.standalone;
  }
  function isStandaloneDisplay() {
    try {
      return Boolean(window.matchMedia?.('(display-mode: standalone)').matches || window.navigator.standalone);
    } catch { return false; }
  }
  function syncMobInstallUi() {
    const banner = document.getElementById('mobInstallBanner');
    const txt = document.getElementById('mobInstallText');
    const btn = document.getElementById('btnMobInstallApp');
    if (!banner) return;
    if (state.mobInstallDismissed || isStandaloneDisplay()) {
      banner.hidden = true;
      return;
    }
    const promptEv = window.__ptInstallPrompt || null;
    if (promptEv) {
      if (txt) txt.textContent = '홈 화면에 peers-team 앱을 설치해 전체 화면으로 실행하세요.';
      if (btn) btn.hidden = false;
      banner.hidden = false;
    } else if (isIosSafariLike()) {
      if (txt) txt.textContent = 'iOS Safari 공유(□↑) → "홈 화면에 추가"로 앱처럼 실행할 수 있습니다.';
      if (btn) btn.hidden = true;
      banner.hidden = false;
    } else {
      if (txt) txt.textContent = '브라우저 메뉴 → "홈 화면에 추가"로 앱처럼 빠르게 열 수 있습니다.';
      if (btn) btn.hidden = true;
      banner.hidden = false;
    }
  }

  // R10-01: 모바일 오버레이 포커스 저장/복원 헬퍼
  function captureMobFocus(layerId, containerEl) {
    if (document.activeElement && document.activeElement !== document.body) {
      state._mobFocusReturn.set(layerId, document.activeElement);
    }
    if (containerEl) {
      requestAnimationFrame(() => {
        const first = containerEl.querySelector('button:not([disabled]):not([hidden]), input:not([disabled]):not([hidden]), a[href], [tabindex]:not([tabindex="-1"])');
        if (first && typeof first.focus === 'function') { try { first.focus(); } catch {} }
      });
    }
  }
  function restoreMobFocus(layerId) {
    const prev = state._mobFocusReturn.get(layerId);
    state._mobFocusReturn.delete(layerId);
    if (prev && typeof prev.focus === 'function' && document.contains(prev)) {
      try { prev.focus(); } catch {}
    }
  }

  const MobLayerStack = (() => {
    const stack = [];
    function syncChrome() {
      const hasDrawer = stack.some(x => x.id === 'drawer' || x.id === 'fab');
      const hasSheet = stack.some(x => x.id === 'inspector' || x.id === 'more' || x.id === 'proj' || x.id === 'action' || x.id === 'inbox' || x.id === 'calpop');
      const mb = document.getElementById('modalBackdrop');
      const cb = document.getElementById('cmdBackdrop');
      const ao = document.getElementById('authOverlay');
      const modalOpen = Boolean(mb && !mb.hidden);
      const cmdOpen = Boolean(cb && !cb.hidden);
      const authOpen = Boolean(ao && !ao.hidden);
      const anyOpen = stack.length > 0 || modalOpen || cmdOpen || authOpen;

      const hasModalLayer = stack.some(x => x.id !== 'room-detail');
      const locksBody = hasModalLayer || modalOpen || cmdOpen || authOpen;
      document.getElementById('mobBackdrop')?.classList.toggle('open', hasDrawer);
      document.getElementById('mobSheetBackdrop')?.classList.toggle('open', hasSheet);
      document.body.classList.toggle('mob-scroll-lock', isMobileViewport() && locksBody);

      const fab = document.getElementById('mobFab');
      if (fab) {
        const onlyFabMenu = stack.length === 1 && stack[0].id === 'fab' && !modalOpen && !cmdOpen && !authOpen;
        fab.classList.toggle('is-hidden', anyOpen && !onlyFabMenu);
      }
    }
    return {
      pushLayer(id, closeFn) {
        const idx = stack.findIndex(x => x.id === id);
        if (idx >= 0) stack.splice(idx, 1);
        stack.push({ id, closeFn });
        syncChrome();
      },
      popLayer(id) {
        if (!id) {
          stack.pop();
        } else {
          const idx = stack.findIndex(x => x.id === id);
          if (idx >= 0) stack.splice(idx, 1);
        }
        syncChrome();
      },
      closeTopLayer() {
        if (!stack.length) return false;
        const top = stack[stack.length - 1];
        if (top && typeof top.closeFn === 'function') {
          const res = top.closeFn();
          syncChrome();
          return res !== false;
        }
        stack.pop();
        syncChrome();
        return true;
      },
      hasOpenLayer() {
        return stack.length > 0;
      },
      syncChrome
    };
  })();

  const MOB_SNAP_MAP = { peek: '48dvh', half: '82dvh', full: '94dvh' };
  const MOB_SNAP_ORDER = ['peek', 'half', 'full'];

  function setMobInspSnap(detent) {
    const d = MOB_SNAP_MAP[detent] ? detent : 'half';
    state.mobInspSnap = d;
    const insp = document.getElementById('rightInspector');
    if (insp) insp.style.setProperty('--mob-sheet-h', MOB_SNAP_MAP[d]);
    const btn = document.getElementById('btnMobInspSnap');
    if (btn) {
      btn.textContent = d === 'full' ? '⤡' : '⤢';
      btn.title = d === 'full' ? '시트 축소' : '시트 확대';
    }
  }

  function openMobInspectorSheet(snap = null) {
    if (!isMobileViewport()) return;
    const insp = document.getElementById('rightInspector');
    if (!insp) return;
    setMobInspSnap(snap || state.mobInspSnap || 'half');
    insp.style.transform = '';
    insp.setAttribute('role', 'dialog');
    insp.setAttribute('aria-modal', 'true');
    insp.classList.add('mob-open');
    MobLayerStack.pushLayer('inspector', closeMobInspectorSheet);
    captureMobFocus('inspector', insp);
  }

  function closeMobInspectorSheet() {
    const insp = document.getElementById('rightInspector');
    if (insp) {
      insp.classList.remove('mob-open', 'mob-dragging');
      insp.removeAttribute('role');
      insp.removeAttribute('aria-modal');
      insp.style.transform = '';
    }
    // WT-01: 과제 선택 상태도 정리하고 할일 보드를 다시 그려 카드 잔여 선택을 없앤다
    // OPS-02: PR·배포(inflight) 선택도 정리 — 닫힌 시트 아래 카드 하이라이트 방지
    if (state.selected?.type === 'project' || state.selected?.type === 'task' || state.selected?.type === 'inflight') state.selected = null;
    const mv = document.getElementById('mainView');
    if (state.tab === 'portfolio' && mv && state.projects.length) renderPortfolioView(mv);
    if (state.tab === 'tasks' && mv) renderTasksView(mv);
    if (state.tab === 'inflight' && mv) renderInflightView(mv);
    MobLayerStack.popLayer('inspector');
    restoreMobFocus('inspector');
  }

  function updateMobInspQuickBar(selObj) {
    const bar = document.getElementById('mobInspQuickBar');
    if (!bar) return;
    if (!selObj) { bar.innerHTML = ''; return; }
    if (selObj.type === 'task' && selObj.data) {
      const t = selObj.data;
      const opts = [
        ['queued', '대기'],
        ['running', '실행'],
        ['verifying', '검증'],
        ['done', '완료'],
        ['blocked', '차단']
      ];
      bar.innerHTML = opts.map(([st, lbl]) =>
        `<button type="button" class="btn xs ${t.status === st ? 'primary' : ''}" data-mob-qst="${st}" data-mob-qid="${esc(t.task_id)}">${lbl}</button>`
      ).join('');
      bar.querySelectorAll('[data-mob-qst]').forEach(b => b.addEventListener('click', async () => {
        try {
          const r = await transitionTaskWithAssigneeGuard(t, b.dataset.mobQst, {
            onSuccess: async res => {
              toast(`${fmtHumanId(b.dataset.mobQid, 'task')} → ${taskStatusKo(b.dataset.mobQst)} 변경됨`, 'ok', undoToastAction(res?._undoEntryId));
              await refreshAll();
              const updated = state.tasks.find(x => x.task_id === b.dataset.mobQid);
              if (updated) await openTaskInspector(updated);
            }
          });
          if (r && r.prompted) return;
        } catch (err) { toast(err.message, 'err'); }
      }));
    } else if (selObj.type === 'milestone' && selObj.data) {
      bar.innerHTML = `<button type="button" class="btn xs cyan" id="mobQuickBcastMs">${icoSvg('megaphone')} 팀원에게 목표 전파</button>`;
      bar.querySelector('#mobQuickBcastMs')?.addEventListener('click', () => broadcastMilestone(selObj.data.milestone_id));
    } else if (selObj.type === 'area' && selObj.data && !selObj.data.approved_by) {
      bar.innerHTML = `<button type="button" class="btn xs emerald" id="mobQuickApproveArea">✓ 영역 승인</button>`;
      bar.querySelector('#mobQuickApproveArea')?.addEventListener('click', () => document.getElementById('btnInspApproveArea')?.click());
    } else {
      bar.innerHTML = '';
    }
  }

  function installMobSheetDrag(sheetEl, handleEl, opts = {}) {
    if (!sheetEl || !handleEl) return;
    let active = false, startY = 0, lastY = 0, lastT = 0, vy = 0, curDy = 0, rafId = 0, pendingY = 0;

    const flushTransform = () => {
      rafId = 0;
      if (!active) return;
      sheetEl.style.transform = `translateY(${pendingY}px)`;
    };
    const begin = (clientY) => {
      active = true;
      startY = lastY = clientY;
      lastT = performance.now();
      vy = 0;
      curDy = 0;
      sheetEl.classList.add('mob-dragging');
    };
    const move = (clientY) => {
      if (!active) return;
      const now = performance.now();
      const dt = Math.max(1, now - lastT);
      vy = (clientY - lastY) / dt;
      lastY = clientY;
      lastT = now;
      const dy = clientY - startY;
      curDy = dy;
      pendingY = opts.isInspector ? Math.max(-140, dy) : Math.max(0, dy);
      if (!rafId) rafId = requestAnimationFrame(flushTransform);
    };
    const end = () => {
      if (!active) return;
      active = false;
      if (rafId) { cancelAnimationFrame(rafId); rafId = 0; }
      sheetEl.classList.remove('mob-dragging');
      const rectH = Math.max(200, sheetEl.getBoundingClientRect().height || 400);
      if (curDy > rectH * 0.25 || vy > 0.5) {
        sheetEl.style.transform = '';
        if (typeof opts.onDismiss === 'function') opts.onDismiss();
        return;
      }
      if (opts.isInspector) {
        const curIdx = MOB_SNAP_ORDER.indexOf(state.mobInspSnap || 'half');
        if (curDy < -55 || vy < -0.45) {
          setMobInspSnap(MOB_SNAP_ORDER[Math.min(2, curIdx + 1)]);
        } else if (curDy > 55) {
          if (curIdx > 0) setMobInspSnap(MOB_SNAP_ORDER[curIdx - 1]);
          else if (typeof opts.onDismiss === 'function') { sheetEl.style.transform = ''; opts.onDismiss(); return; }
        }
      }
      sheetEl.style.transform = '';
    };

    const cancelDrag = () => {
      if (!active) return;
      active = false;
      curDy = 0;
      vy = 0;
      if (rafId) { cancelAnimationFrame(rafId); rafId = 0; }
      sheetEl.classList.remove('mob-dragging');
      sheetEl.style.transform = '';
    };

    handleEl.addEventListener('pointerdown', ev => {
      if (!isMobileViewport()) return;
      if (ev.target.closest('button:not(.mob-sheet-grabber)')) return;
      begin(ev.clientY);
      try { handleEl.setPointerCapture(ev.pointerId); } catch {}
    });
    handleEl.addEventListener('pointermove', ev => { if (active) move(ev.clientY); });
    handleEl.addEventListener('pointerup', end);
    handleEl.addEventListener('pointercancel', cancelDrag);

    // R02-04: 시트 본문 최상단(scrollTop <= 0)에서만 아래로 당겨 닫기 허용
    if (opts.bodyEl) {
      let bodyStartY = 0, bodyDragging = false;
      opts.bodyEl.addEventListener('touchstart', ev => {
        if (!isMobileViewport() || !ev.touches || ev.touches.length !== 1) return;
        bodyStartY = ev.touches[0].clientY;
        bodyDragging = false;
      }, { passive: true });
      opts.bodyEl.addEventListener('touchmove', ev => {
        if (!isMobileViewport() || !ev.touches || ev.touches.length !== 1) return;
        const y = ev.touches[0].clientY;
        const dy = y - bodyStartY;
        if (!bodyDragging && opts.bodyEl.scrollTop <= 0 && dy > 10) {
          bodyDragging = true;
          begin(y);
        } else if (bodyDragging) {
          move(y);
        }
      }, { passive: true });
      opts.bodyEl.addEventListener('touchend', () => {
        if (bodyDragging) { bodyDragging = false; end(); }
      }, { passive: true });
      opts.bodyEl.addEventListener('touchcancel', () => {
        if (bodyDragging) { bodyDragging = false; cancelDrag(); }
      }, { passive: true });
    }
  }

  function closeMobDrawer() {
    const d = document.getElementById('mobSidebarDrawer');
    if (d) { d.classList.remove('open'); d.style.transform = ''; d.setAttribute('aria-hidden', 'true'); }
    document.getElementById('btnMobDrawer')?.setAttribute('aria-expanded', 'false');
    MobLayerStack.popLayer('drawer');
    restoreMobFocus('drawer');
  }

  function renderMobSidebarDrawer() {
    const body = document.getElementById('mobSidebarDrawerBody');
    if (!body) return;
    const srcTree = document.getElementById('subSidebarTree');
    const saved = loadSavedViews();
    const projs = state.projects || [];
    body.innerHTML = `
      <div class="insp-sec" style="padding:10px">
        <h4>빠른 이동</h4>
        <div style="display:grid;grid-template-columns:repeat(2,minmax(0,1fr));gap:6px">
          ${['portfolio', 'wbs', 'tasks', 'threads', 'devices'].map(k => {
            const m = TAB_META[k];
            const isActive = (state.tab === 'areas' || state.tab === 'inflight') ? k === 'tasks' : state.tab === k;
            return `<button type="button" class="btn sm ${isActive ? 'primary' : ''}" data-mob-dr-tab="${k}" style="justify-content:flex-start">${esc(m.num)} ${esc(m.label)}</button>`;
          }).join('')}
        </div>
      </div>
      <div class="insp-sec" style="padding:10px">
        <div style="display:flex;align-items:center;justify-content:space-between;gap:6px">
          <h4 style="margin:0">프로젝트 (${projs.length})</h4>
          <div style="display:flex;align-items:center;gap:6px;flex-shrink:0">
            <button type="button" class="btn xs ${state.includeArchived ? 'cyan' : 'ghost'}" id="btnMobDrArchived" aria-pressed="${state.includeArchived ? 'true' : 'false'}" style="min-height:36px">${state.includeArchived ? '보관 켜짐' : '+ 보관'}</button>
            <button type="button" class="btn xs ghost" id="btnMobDrProjSheet" style="min-height:36px">전체 전환 ›</button>
          </div>
        </div>
        <button type="button" class="mob-sheet-row ${!state.projectId ? 'active' : ''}" data-mob-dr-proj="">
          <span>${!state.projectId ? '✓ ' : ''}전체 포트폴리오</span><span class="badge">${projs.length}</span>
        </button>
        ${projs.map(p => {
          const s = p.summary || {};
          const pct = readHubProgress(s, { doneKey: 'task_done', totalKey: 'task_total' }).pct;
          const isCur = state.projectId === p.project_id;
          return `<button type="button" class="mob-sheet-row ${isCur ? 'active' : ''}" data-mob-dr-proj="${esc(p.project_id)}">
            <span style="min-width:0;overflow:hidden;text-overflow:ellipsis;white-space:nowrap">${isCur ? '✓ ' : ''}${esc(p.name)}</span>
            ${p.status === 'archived' ? '<span class="badge" style="margin-right:4px">보관</span>' : ''}
            <span class="badge tabular-nums">${pct}%</span>
          </button>`;
        }).join('')}
      </div>
      ${saved.length ? `
        <details class="mob-drawer-adv">
          <summary>저장된 필터 뷰 (${saved.length})</summary>
          <div class="mob-drawer-adv-body">
          ${saved.map((v, idx) => `<button type="button" class="mob-sheet-row" data-mob-dr-view-idx="${idx}"><span>★ ${esc(v.name)}</span><span class="badge">${esc(TAB_META[resolveLegacyTab(v.tab)]?.label || v.tab)}</span></button>`).join('')}
          </div>
        </details>` : ''}
      <details class="mob-drawer-adv">
        <summary>기타 도구</summary>
        <div class="mob-drawer-adv-body">
          <button type="button" class="mob-sheet-row" id="btnMobDrTools"><span>${icoSvg('gear')} 도구 · 설정 더보기</span><span>→</span></button>
          <button type="button" class="mob-sheet-row" id="btnMobDrOnb"><span>${icoSvg('sparkle')} 시작하기 · 온보딩</span><span>→</span></button>
          <button type="button" class="mob-sheet-row" id="btnMobDrGuide"><span>${icoSvg('book')} 인앱 가이드 · Doctor</span><span>→</span></button>
          <button type="button" class="mob-sheet-row" id="btnMobDrNewProj"><span>+ 새 프로젝트 등록</span><span>→</span></button>
        </div>
      </details>
      ${srcTree ? `<div class="muted" style="font-size:12px;padding:0 4px">왼쪽으로 밀거나 바깥을 탭해 닫기</div>` : ''}
    `;
    body.querySelectorAll('[data-mob-dr-tab]').forEach(b => b.addEventListener('click', () => {
      closeMobDrawer();
      switchTab(b.dataset.mobDrTab);
    }));
    body.querySelectorAll('[data-mob-dr-proj]').forEach(b => b.addEventListener('click', async () => {
      state.projectId = b.dataset.mobDrProj;
      state.milestoneId = '';
      closeMobDrawer();
      if (state.projectId && state.tab === 'portfolio') state.tab = 'wbs';
      syncTabUi();
      await refreshAll();
    }));
    body.querySelectorAll('[data-mob-dr-view-idx]').forEach(b => b.addEventListener('click', async () => {
      const v = saved[Number(b.dataset.mobDrViewIdx)];
      if (!v) return;
      closeMobDrawer();
      await applySavedView(v);
    }));
    body.querySelector('#btnMobDrProjSheet')?.addEventListener('click', () => { closeMobDrawer(); openMobProjSheet(); });
    body.querySelector('#btnMobDrArchived')?.addEventListener('click', async () => {
      await setIncludeArchived(!state.includeArchived, { reopenMobDrawer: true });
    });
    body.querySelector('#btnMobDrTools')?.addEventListener('click', () => { closeMobDrawer(); openMobMoreSheet(); });
    body.querySelector('#btnMobDrOnb')?.addEventListener('click', () => { closeMobDrawer(); openOnboardingHome(); });
    body.querySelector('#btnMobDrGuide')?.addEventListener('click', () => { closeMobDrawer(); openGuideModal('quickstart'); });
    body.querySelector('#btnMobDrNewProj')?.addEventListener('click', () => { closeMobDrawer(); openProjectModal(null); });
  }

  function openMobDrawer() {
    renderMobSidebarDrawer();
    const d = document.getElementById('mobSidebarDrawer');
    if (d) { d.classList.add('open'); d.setAttribute('aria-hidden', 'false'); }
    document.getElementById('btnMobDrawer')?.setAttribute('aria-expanded', 'true');
    MobLayerStack.pushLayer('drawer', closeMobDrawer);
    captureMobFocus('drawer', d);
    triggerMobHaptic();
  }

  function closeMobMoreSheet() {
    const s = document.getElementById('mobMoreSheet');
    if (s) { s.classList.remove('open'); s.style.transform = ''; s.setAttribute('aria-hidden', 'true'); }
    document.getElementById('btnMobMore')?.setAttribute('aria-expanded', 'false');
    MobLayerStack.popLayer('more');
    restoreMobFocus('more');
  }

  function openMobMoreSheet() {
    syncMobHapticsUi();
    syncMobInstallUi();
    const s = document.getElementById('mobMoreSheet');
    if (s) {
      const projVal = document.getElementById('mobMoreProjVal');
      const curProj = state.projects.find(p => p.project_id === state.projectId);
      if (projVal) projVal.textContent = curProj ? curProj.name : `전체 (${state.projects.length})`;
      s.classList.add('open');
      s.setAttribute('aria-hidden', 'false');
    }
    document.getElementById('btnMobMore')?.setAttribute('aria-expanded', 'true');
    MobLayerStack.pushLayer('more', closeMobMoreSheet);
    captureMobFocus('more', s);
    triggerMobHaptic();
  }

  function closeMobProjSheet() {
    const s = document.getElementById('mobProjSheet');
    if (s) { s.classList.remove('open'); s.style.transform = ''; s.setAttribute('aria-hidden', 'true'); }
    document.getElementById('btnMobProjSwitch')?.setAttribute('aria-expanded', 'false');
    MobLayerStack.popLayer('proj');
    restoreMobFocus('proj');
  }

  function renderMobProjSheetList(q = '') {
    const listEl = document.getElementById('mobProjList');
    if (!listEl) return;
    const prefs = loadPfPrefs();
    const term = String(q || '').trim().toLowerCase();
    const projs = [...(state.projects || [])]
      .filter(p => !term || `${p.name} ${p.project_id} ${p.repo || ''}`.toLowerCase().includes(term))
      .sort((a, b) => Number(prefs.pinned.has(b.project_id)) - Number(prefs.pinned.has(a.project_id)));
    listEl.innerHTML = `
      <button type="button" class="mob-sheet-row ${state.includeArchived ? 'active' : ''}" id="btnMobProjSheetArchived" aria-pressed="${state.includeArchived ? 'true' : 'false'}">
        <span>종료·보관 프로젝트 포함</span>
        <span class="badge ${state.includeArchived ? 'cyan' : ''}">${state.includeArchived ? '켜짐' : '꺼짐'}</span>
      </button>
      <button type="button" class="mob-sheet-row ${!state.projectId ? 'active' : ''}" data-mob-pick-proj="">
        <span style="display:flex;align-items:center;gap:8px;min-width:0">
          ${!state.projectId ? '<span style="color:var(--cyan);font-weight:800" aria-hidden="true">✓</span>' : ''}
          <b>전체 포트폴리오</b>
        </span>
        <span class="badge tabular-nums">${(state.projects || []).length}개</span>
      </button>
      ${projs.map(p => {
        const s = p.summary || {};
        const pct = readHubProgress(s, { doneKey: 'task_done', totalKey: 'task_total' }).pct;
        const pinned = prefs.pinned.has(p.project_id);
        const hasRisk = (s.task_blocked || 0) > 0 || (s.drift_count || 0) > 0;
        const isActive = state.projectId === p.project_id;
        // MOB3-R01-6: 프로젝트 시트 경량화 — 1줄 타이틀 + 진행률/결단 배지
        return `<button type="button" class="mob-sheet-row mob-proj-row ${isActive ? 'active' : ''}" data-mob-pick-proj="${esc(p.project_id)}">
          <span class="mob-proj-row-title">${isActive ? '<span style="color:var(--cyan);font-weight:800;flex-shrink:0" aria-hidden="true">✓</span>' : ''}${pinned ? '<span aria-hidden="true" style="flex-shrink:0">★</span>' : ''}<span style="min-width:0;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;font-weight:700">${esc(p.name)}</span></span>
          ${p.status === 'archived' ? '<span class="badge" style="margin-right:4px">보관</span>' : ''}
          <span class="badge ${hasRisk ? 'danger' : 'ok'} tabular-nums" title="${pct}% 진행${hasRisk ? ' · 결단·차단 주의' : ''}">${pct}%${hasRisk ? ' ⚠' : ''}</span>
        </button>`;
      }).join('')}
    `;
    listEl.querySelectorAll('[data-mob-pick-proj]').forEach(b => b.addEventListener('click', async () => {
      state.projectId = b.dataset.mobPickProj;
      state.milestoneId = '';
      closeMobProjSheet();
      await refreshAll();
    }));
    listEl.querySelector('#btnMobProjSheetArchived')?.addEventListener('click', async () => {
      await setIncludeArchived(!state.includeArchived, { reopenMobProjList: true });
    });
  }

  function openMobProjSheet() {
    const inp = document.getElementById('mobProjFilterInput');
    if (inp) inp.value = '';
    renderMobProjSheetList('');
    const s = document.getElementById('mobProjSheet');
    if (s) { s.classList.add('open'); s.setAttribute('aria-hidden', 'false'); }
    document.getElementById('btnMobProjSwitch')?.setAttribute('aria-expanded', 'true');
    MobLayerStack.pushLayer('proj', closeMobProjSheet);
    captureMobFocus('proj', s);
    triggerMobHaptic();
  }

  function closeMobActionSheet() {
    const s = document.getElementById('mobActionSheet');
    if (s) { s.classList.remove('open'); s.style.transform = ''; s.setAttribute('aria-hidden', 'true'); }
    MobLayerStack.popLayer('action');
    restoreMobFocus('action');
  }

  function openMobActionSheet(title, bodyHtml, footHtml = '', onBind = null) {
    const s = document.getElementById('mobActionSheet');
    if (!s) return;
    document.getElementById('mobActionSheetTitle').textContent = title;
    const body = document.getElementById('mobActionSheetBody');
    const foot = document.getElementById('mobActionSheetFoot');
    body.innerHTML = bodyHtml;
    if (footHtml) {
      foot.innerHTML = footHtml;
      foot.hidden = false;
    } else {
      foot.innerHTML = '';
      foot.hidden = true;
    }
    s.classList.add('open');
    s.setAttribute('aria-hidden', 'false');
    MobLayerStack.pushLayer('action', closeMobActionSheet);
    if (typeof onBind === 'function') onBind(body, foot);
    captureMobFocus('action', s);
    triggerMobHaptic();
  }

  // =========================================================
  // MOB3-R02: 전용 통합 액션 센터 바텀시트 (#mobInboxSheet) & 원탭 복귀 플로팅 필
  // =========================================================
  const MOB3_KIND_LABELS = { blocker: '차단', risk: '리스크', decision: '결단', discussion: '논의', agreement: '합의' };
  const UXI_THREAD_KIND_LABELS = {
    blocker: '막힘', risk: '위험', agreement: '협의', decision: '확정', discussion: '논의',
    // TEAM-03: 인박스 관문 유형 한글 라벨 (결정 보드·표 공통)
    blocked_task: '차단 해제', merge_pr: 'PR 병합', check_task: '검증 확인', unattributed_check: '확인 필요',
    task_proposal: '제안 승인', member_check: '팀원 검증', area_approval: '영역 승인', thread: '스레드',
    stalled_assignment: '시작 안 됨', link_unconfirmed: '연결 확인', link_conflict: 'fork_id 충돌'
  };
  function uxiThreadKindLabel(kind) {
    return UXI_THREAD_KIND_LABELS[String(kind || 'discussion')] || '논의';
  }
  function plainMergeStateLabel(v) {
    const raw = String(v || '').trim();
    const key = raw.toLowerCase();
    const map = {
      clean: '정상', dirty: '수정 중', unstable: '불안정', blocked: '차단됨', behind: '뒤처짐',
      passing: 'CI 통과', success: 'CI 통과', failing: 'CI 실패', failure: 'CI 실패', pending: '확인 중',
      unknown: '확인 필요', draft: '초안', merged: '머지됨', closed: '닫힘'
    };
    return map[key] || raw || '-';
  }

  function collectMobUrgentActions() {
    const acts = [];
    // (a) 결단·CI실패 PR (need_you / failing)
    const infSections = (state.inflight && state.inflight.sections) || [];
    infSections.forEach(sec => {
      (sec.items || []).forEach(it => {
        const failing = String(it.ci_status || '') === 'failing';
        const needYou = Boolean(it.need_you);
        if (!needYou && !failing) return;
        const who = (it.assignee && (it.assignee.display_name || it.assignee.peer_id)) || '에이전트';
        acts.push({
          kind: 'pr', cls: 'danger', type: failing ? 'CI 실패' : '결단 필요',
          title: `PR #${it.pr_number || it.id} · ${it.area_name || it.area_id || ''}`.replace(/\s+$/, ''),
          meta: `${who} · ${plainMergeStateLabel(it.mergeable_state || it.ci_status || '-')}`,
          jumpTab: 'inflight', jumpId: String(it.id || ''), jumpKind: 'pr'
        });
      });
    });
    // (b) 미승인 영역
    (state.areas || []).forEach(a => {
      if (a.approved_by) return;
      acts.push({
        kind: 'area', cls: 'warn', type: '영역 승인',
        title: `영역 ${a.name || a.area_id} 승인 대기`,
        meta: `브랜치 ${a.branch || '-'} · CI ${a.ci_status || '-'}`,
        jumpTab: 'areas', jumpId: String(a.area_id || ''), jumpKind: 'area'
      });
    });
    // (c) 차단된 할일
    (state.tasks || []).forEach(t => {
      if (t.status !== 'blocked' && t.status !== 'failed') return;
      acts.push({
        kind: 'task', cls: 'danger', type: '차단',
        title: t.title || t.task_id,
        meta: `${fmtHumanId(t.task_id, 'task')} · ${t.assignee_id || t.assignee_host || '미할당'}`,
        jumpTab: 'tasks', jumpId: String(t.task_id), jumpKind: 'task'
      });
    });
    // (d) 긴급·결단 스레드 (미응답 질문 카드 포함)
    (state.threads || []).forEach(t => {
      if (t.status === 'resolved' || t.status === 'deferred') return;
      if (isHubAutoBlockerForBlockedTask(t, state.tasks)) return;
      const urgent = t.severity === 'critical' || t.status === 'needs_human' || t.kind === 'blocker' || t.kind === 'decision';
      if (!urgent) return;
      acts.push({
        kind: 'thread', cls: t.kind === 'blocker' || t.severity === 'critical' ? 'danger' : 'warn',
        type: MOB3_KIND_LABELS[t.kind] || '결단',
        title: t.title || t.thread_id,
        meta: `${fmtHumanId(t.thread_id, 'thread')} · ${t.area_name || t.area_id || 'core'} · 코멘트 ${t.comment_count || 0}`,
        jumpTab: 'threads', jumpId: String(t.thread_id), jumpKind: 'thread'
      });
    });
    // (d-2) 증거 연결 확인·fork_id 충돌 인박스 항목
    (state.inbox || []).forEach(ib => {
      if (!ib) return;
      if (ib.kind !== 'link_unconfirmed' && ib.kind !== 'link_conflict') return;
      const meta = (ib.meta && typeof ib.meta === 'object') ? ib.meta : {};
      const isConflict = ib.kind === 'link_conflict';
      const tid = String(meta.task_id || ib.ref_id || '').trim();
      const forkId = String(meta.fork_id || '').trim();
      const shortHead = String(meta.target_head || '').trim().slice(0, 7);
      const parts = [];
      if (isConflict) {
        if (forkId) parts.push(`fork_id ${forkId}`);
        const cids = Array.isArray(meta.conflicting_task_ids) ? meta.conflicting_task_ids.filter(Boolean) : [];
        if (cids.length) parts.push(`할일 ${cids.join(', ')}`);
      } else {
        if (meta.reporter_host_id) parts.push(String(meta.reporter_host_id));
        if (shortHead) parts.push(shortHead);
        if (forkId) parts.push(`fork_id ${forkId}`);
      }
      acts.push({
        kind: 'thread', cls: 'warn',
        type: isConflict ? 'fork_id 충돌' : '연결 확인',
        title: ib.title || (isConflict ? '같은 fork_id가 여러 할일에 적혀 있어요' : '통과가 왔는데 이 할일의 것인지 확실하지 않아요'),
        meta: parts.join(' · ') || tid || '-',
        jumpTab: 'threads', jumpId: tid || String(ib.id || ''), jumpKind: 'task'
      });
    });
    // (e) 폴백: 위 항목이 진짜 0개일 때만 최근 우선 과제/스레드로 명확한 카드 보장
    if (!acts.length) {
      const openTask = (state.tasks || []).find(t => t.status !== 'done' && t.status !== 'human_closed' && t.status !== 'cancelled');
      if (openTask) {
        acts.push({
          kind: 'task', cls: 'warn', type: '진행',
          title: openTask.title || openTask.task_id,
          meta: `${fmtHumanId(openTask.task_id, 'task')} · ${openTask.status}`,
          jumpTab: 'tasks', jumpId: String(openTask.task_id), jumpKind: 'task'
        });
      }
      const openThr = (state.threads || []).find(t => t.status !== 'resolved');
      if (openThr) {
        acts.push({
          kind: 'thread', cls: 'warn', type: MOB3_KIND_LABELS[openThr.kind] || '논의',
          title: openThr.title || openThr.thread_id,
          meta: `${fmtHumanId(openThr.thread_id, 'thread')} · ${openThr.area_name || 'core'}`,
          jumpTab: 'threads', jumpId: String(openThr.thread_id), jumpKind: 'thread'
        });
      }
    }
    return acts.slice(0, 12);
  }

  function renderMobInboxSheet() {
    const body = document.getElementById('mobInboxSheetBody');
    if (!body) return;
    const acts = collectMobUrgentActions();
    state._mobInboxCount = acts.length;
    if (!acts.length) {
      body.innerHTML = `
        <div class="mob-inbox-empty">
          <div class="mob-inbox-empty-ico" aria-hidden="true">✓</div>
          <b>지금 처리할 일이 없습니다</b>
          <p>결단 대기 · 차단 · 미승인 항목이 생기면 이곳에 자동으로 모입니다.</p>
          <div class="mob-inbox-empty-acts">
            <button type="button" class="btn sm primary" data-act-jump data-jump-tab="tasks" data-jump-kind="tab">할일 보드 가기</button>
            <button type="button" class="btn sm" data-act-jump data-jump-tab="portfolio" data-jump-kind="tab">포트폴리오 가기</button>
          </div>
        </div>`;
    } else {
      const cnt = k => acts.filter(a => a.kind === k).length;
      body.innerHTML = `
        <div class="mob-inbox-sum" role="status">
          <span class="badge danger">결단 ${cnt('pr') + cnt('thread')}</span>
          <span class="badge warn">차단 ${cnt('task')}</span>
          <span class="badge indigo">승인 ${cnt('area')}</span>
          <span class="mono muted">총 ${acts.length}건</span>
        </div>
        ${acts.map(a => `
          <button type="button" class="mob-act-item" data-act-jump data-jump-tab="${esc(a.jumpTab)}" data-jump-id="${esc(a.jumpId)}" data-jump-kind="${esc(a.jumpKind)}">
            <span class="mob-act-main">
              <span class="mob-act-top"><span class="badge ${a.cls}">${esc(a.type)}</span><span class="mono muted mob-act-id">${esc(fmtHumanId(a.jumpId, a.jumpKind))}</span></span>
              <b class="mob-act-title">${esc(a.title)}</b>
              <span class="mob-act-meta">${esc(a.meta)}</span>
            </span>
            <span class="mob-act-chev" aria-hidden="true">›</span>
          </button>`).join('')}
      `;
    }
    body.querySelectorAll('[data-act-jump]').forEach(b => b.addEventListener('click', () => {
      closeMobInboxSheet();
      mobNavigateWithReturn(b.dataset.jumpTab, { id: b.dataset.jumpId || '', kind: b.dataset.jumpKind || 'tab' });
    }));
  }

  function closeMobInboxSheet() {
    const s = document.getElementById('mobInboxSheet');
    if (s) { s.classList.remove('open'); s.style.transform = ''; s.setAttribute('aria-hidden', 'true'); }
    MobLayerStack.popLayer('inbox');
    restoreMobFocus('inbox');
  }

  function openMobInboxSheet() {
    renderMobInboxSheet();
    syncMobAlertBadge();
    const s = document.getElementById('mobInboxSheet');
    if (s) { s.classList.add('open'); s.setAttribute('aria-hidden', 'false'); }
    MobLayerStack.pushLayer('inbox', closeMobInboxSheet);
    captureMobFocus('inbox', s);
    triggerMobHaptic();
  }

  function syncMobAlertBadge() {
    const badge = document.getElementById('mobAlertBadge');
    if (!badge) return;
    const n = typeof state._mobInboxCount === 'number' && state._mobInboxCount
      ? state._mobInboxCount
      : collectMobUrgentActions().length;
    badge.textContent = n;
    badge.hidden = n === 0;
  }

  function mobReturnLabelFor(tab) {
    const m = TAB_META[tab];
    const name = (m && m.label) || tab;
    return `← ${name}으로 돌아가기`;
  }

  function showMobReturnPill(label) {
    const wrap = document.getElementById('mobReturnPillWrap');
    const pill = document.getElementById('mobReturnPill');
    if (!wrap || !pill) return;
    if (label) pill.textContent = label;
    wrap.hidden = false;
  }

  function hideMobReturnPill(clearStack = false) {
    if (clearStack && Array.isArray(state.mobReturnStack)) state.mobReturnStack.length = 0;
    const wrap = document.getElementById('mobReturnPillWrap');
    if (wrap) wrap.hidden = true;
  }

  async function mobNavigateWithReturn(targetTab, opts = {}) {
    if (!TAB_META[targetTab]) return;
    const mainEl = document.getElementById('mainView');
    state.mobReturnStack = state.mobReturnStack || [];
    state.mobReturnStack.push({
      tab: state.tab,
      scrollTop: mainEl ? Math.round(mainEl.scrollTop) : 0,
      label: mobReturnLabelFor(state.tab)
    });
    const jumpId = String(opts.id || '');
    if (targetTab === 'inflight') {
      if (jumpId && (opts.kind === 'pr' || opts.kind === 'inflight')) {
        await openRef({ kind: 'pr', id: jumpId });
      } else {
        await openList({ kind: 'pr', filter: state.projectId ? { project: state.projectId } : {} });
      }
      showMobReturnPill(state.mobReturnStack.length ? state.mobReturnStack[state.mobReturnStack.length - 1].label : '');
      triggerMobHaptic();
      return;
    }
    if (targetTab === 'areas') {
      if (jumpId && opts.kind === 'area') {
        await openRef({ kind: 'area', id: jumpId });
      } else {
        await openList({ kind: 'area', filter: state.projectId ? { project: state.projectId } : {} });
      }
      showMobReturnPill(state.mobReturnStack.length ? state.mobReturnStack[state.mobReturnStack.length - 1].label : '');
      triggerMobHaptic();
      return;
    }
    await switchTab(targetTab);
    if (jumpId && opts.kind === 'thread') {
      state.activeThreadId = jumpId;
      state.threadViewMode = 'room';
      state.adrDrawerOpen = false;
      if (isMobileViewport()) {
        state.mobRoomPane = 'detail';
        MobLayerStack.pushLayer('room-detail', () => {
          state.mobRoomPane = 'list';
          MobLayerStack.popLayer('room-detail');
          if (state.tab === 'threads') renderThreadsView(document.getElementById('mainView'));
        });
      }
      await ensureThreadDetail(jumpId);
      if (state.tab === 'threads') renderThreadsView(document.getElementById('mainView'));
      if (!isMobileViewport()) await openThreadInspector(jumpId);
    } else if (jumpId && opts.kind === 'task') {
      const t = state.tasks.find(x => x.task_id === jumpId);
      if (t) await openTaskInspector(t);
    } else if (jumpId && opts.kind === 'area') {
      const a = state.areas.find(x => x.area_id === jumpId || x.name === jumpId);
      if (a) openAreaInspector(a);
    } else if (jumpId && opts.kind === 'inflight') {
      const it = ((state.inflight && state.inflight.sections) || []).flatMap(s => s.items || []).find(x => x.id === jumpId);
      if (it) await openInflightInspector(it);
    }
    showMobReturnPill(state.mobReturnStack.length ? state.mobReturnStack[state.mobReturnStack.length - 1].label : '');
    triggerMobHaptic();
  }

  async function mobReturnToPrevious() {
    state.mobReturnStack = state.mobReturnStack || [];
    const prev = state.mobReturnStack.pop();
    hideMobReturnPill(false);
    if (!prev) return;
    if (prev.tab === 'inflight') await openList({ kind: 'pr', filter: state.projectId ? { project: state.projectId } : {} });
    else if (prev.tab === 'areas') await openList({ kind: 'area', filter: state.projectId ? { project: state.projectId } : {} });
    else await switchTab(prev.tab);
    const mainEl = document.getElementById('mainView');
    if (mainEl && prev.scrollTop) mainEl.scrollTop = prev.scrollTop;
    triggerMobHaptic();
  }

  function closeMobFabMenu(opts = {}) {
    const menu = document.getElementById('mobFabMenu');
    const fab = document.getElementById('mobFab');
    const wasOpen = Boolean(menu && !menu.hidden);
    if (menu) menu.hidden = true;
    if (fab) { fab.classList.remove('is-open'); fab.setAttribute('aria-expanded', 'false'); }
    MobLayerStack.popLayer('fab');
    if (wasOpen && opts.restoreFocus !== false && fab && document.contains(fab)) {
      try { fab.focus(); } catch {}
    }
  }

  function toggleMobFabMenu() {
    const menu = document.getElementById('mobFabMenu');
    const fab = document.getElementById('mobFab');
    if (!menu || !fab) return;
    if (!menu.hidden) { closeMobFabMenu(); return; }
    // MOB3-R01-3: 컨텍스트 우선 — 현재 탭의 주 생성 액션을 맨 위로 정렬하고 .is-primary 하이라이트
    const priMap = { tasks: 'task', threads: 'thread', devices: 'device', portfolio: 'project', wbs: 'task', areas: 'project', inflight: 'task' };
    const priAct = priMap[state.tab] || '';
    const items = Array.from(menu.querySelectorAll('.mob-fab-item'));
    if (priAct) {
      const pri = items.find(it => it.dataset.mobFabAct === priAct);
      if (pri && pri !== items[0]) menu.insertBefore(pri, items[0]);
    }
    items.forEach(it => it.classList.toggle('is-primary', Boolean(priAct) && it.dataset.mobFabAct === priAct));
    menu.hidden = false;
    fab.classList.add('is-open');
    fab.setAttribute('aria-expanded', 'true');
    MobLayerStack.pushLayer('fab', () => closeMobFabMenu());
    requestAnimationFrame(() => {
      const firstItem = menu.querySelector('.mob-fab-item');
      if (firstItem && !menu.hidden) {
        try { firstItem.focus(); } catch {}
      }
    });
  }

  // R04-08: 모바일 터치 상태 전이 액션 시트 (현재 상태 배지, 추천 다음 단계 강조, ID 복사 & 인스펙터)
  function openMobTaskMoveSheet(taskId) {
    const t = state.tasks.find(x => x.task_id === taskId) || findWbsTask(taskId);
    if (!t) return;
    const recSt = nextQuickStatus(t.status);
    const states = [
      { key: 'queued', label: '대기 (queued)', desc: '작업 대기열로 이동' },
      { key: 'running', label: '실행 중 (running)', desc: '에이전트 실행 상태로 전환' },
      { key: 'verifying', label: '검증 중 (verifying)', desc: '테스트·리뷰 검증 단계로 이동' },
      { key: 'done', label: '완료 (done)', desc: '작업 완료 처리' },
      { key: 'blocked', label: '차단 (blocked)', desc: '이슈·의존성 차단으로 표시' }
    ];
    const bodyHtml = `
      <div style="display:flex;align-items:center;justify-content:space-between;gap:8px;padding:2px 2px 6px;border-bottom:1px solid var(--border)">
        <div style="min-width:0;flex:1">
          <div style="display:flex;align-items:center;gap:6px;margin-bottom:2px">
            <span class="mono" style="font-size:12px;font-weight:700;color:var(--soft)">${esc(fmtHumanId(t.task_id, 'task'))}</span>
            ${statusBadge(t.status)}
          </div>
          <div style="font-size:14px;font-weight:700;color:var(--text);overflow:hidden;text-overflow:ellipsis;white-space:nowrap">${esc(t.title)}</div>
        </div>
      </div>
      ${states.map(st => {
        const isCur = t.status === st.key;
        const isRec = !isCur && recSt === st.key;
        return `
          <button type="button" class="mob-sheet-row ${isCur ? 'active' : (isRec ? 'recommended' : '')}" data-mob-move-st="${st.key}">
            <span><b>${st.label}</b><br><small>${st.desc}</small></span>
            ${isCur ? '<span class="badge cyan">현재</span>' : (isRec ? '<span class="badge ok">추천 →</span>' : '<span style="color:var(--soft)">→</span>')}
          </button>
        `;
      }).join('')}
      <div style="display:grid;grid-template-columns:1fr 1fr;gap:8px;padding-top:4px">
        <button type="button" class="btn sm" id="btnMobMoveCopyId" style="min-height:44px">⧉ ID 복사</button>
        <button type="button" class="btn sm primary" id="btnMobMoveOpenInsp" style="min-height:44px">상세 인스펙터</button>
      </div>
    `;
    openMobActionSheet('과제 상태 이동', bodyHtml, '', body => {
      body.querySelectorAll('[data-mob-move-st]').forEach(b => b.addEventListener('click', async () => {
        const nextSt = b.dataset.mobMoveSt;
        closeMobActionSheet();
        if (nextSt === t.status) return;
        try {
          const r = await transitionTaskWithAssigneeGuard(t, nextSt, {
            onSuccess: async res => {
              toast(`${fmtHumanId(t.task_id, 'task')} → ${taskStatusKo(nextSt)} 이동됨`, 'ok', undoToastAction(res?._undoEntryId));
              await refreshAll();
            }
          });
          if (r && r.prompted) return;
        } catch (err) { toast(`전이 불가: ${err.message}`, 'err'); }
      }));
      body.querySelector('#btnMobMoveCopyId')?.addEventListener('click', async () => {
        try { await navigator.clipboard.writeText(t.task_id); toast(`${t.task_id} 복사됨`, 'ok'); }
        catch { toast(t.task_id, 'info'); }
        closeMobActionSheet();
      });
      body.querySelector('#btnMobMoveOpenInsp')?.addEventListener('click', () => {
        closeMobActionSheet();
        openTaskInspector(t);
      });
    });
  }

  // R03-10: 모바일 활성 필터 복구 배너
  function renderMobActiveFilterBanner(el) {
    if (!el || !isMobileViewport()) return;
    el.querySelector('.mob-active-filter-bar')?.remove();
    const parts = [];
    if (state.search && state.search.trim()) parts.push(`검색 "${state.search.trim()}"`);
    if (state.tab === 'portfolio' && state.pfFilter && state.pfFilter !== 'all') parts.push(`상태: ${state.pfFilter}`);
    if (state.tab === 'wbs') {
      if (state.wbsQuickFilter && state.wbsQuickFilter !== 'all') parts.push(`WBS: ${state.wbsQuickFilter}`);
      if (state.wbsCriticalOnly) parts.push('차단·지연 강조');
    }
    if (state.tab === 'tasks' && state.taskFacets) {
      const f = state.taskFacets;
      if (f.status) parts.push(`상태: ${f.status}`);
      if (f.priority) parts.push(`우선순위: ${f.priority}`);
      if (f.area) parts.push(`영역: ${f.area}`);
      if (f.host) parts.push(`장치: ${f.host}`);
      if (f.blockedOnly) parts.push('차단만');
      if (f.withPrOnly) parts.push('PR·증거');
      if (f.mineOnly) parts.push('내 할일');
    }
    if (state.tab === 'areas' && state.areaFilter && state.areaFilter !== 'all') parts.push(`영역 필터`);
    if (state.tab === 'inflight' && ((state.infStageFilter && state.infStageFilter !== 'all') || state.infOneWayOnly)) parts.push('PR 필터');
    if (state.tab === 'threads' && ((state.roomCategory && state.roomCategory !== 'all') || (state.roomKindFilter && state.roomKindFilter !== 'all'))) parts.push('논의 필터');
    if (!parts.length) return;
    const bar = document.createElement('div');
    bar.className = 'mob-active-filter-bar';
    bar.setAttribute('role', 'region');
    bar.setAttribute('aria-label', '활성 필터 안내');
    bar.innerHTML = `<span style="min-width:0;overflow:hidden;text-overflow:ellipsis;white-space:nowrap">필터 ${parts.length}건 활성 · ${esc(parts.join(', '))}</span><button type="button" class="btn xs danger-outline" id="btnMobClearActiveFilters">필터 초기화</button>`;
    el.prepend(bar);
    bar.querySelector('#btnMobClearActiveFilters')?.addEventListener('click', () => {
      state.search = '';
      state.pfFilter = 'all';
      state.wbsQuickFilter = 'all';
      state.wbsCriticalOnly = false;
      state.taskFacets = { status: '', priority: '', area: '', host: '', blockedOnly: false, withPrOnly: false, mineOnly: false };
      state.areaFilter = 'all';
      state.infStageFilter = 'all';
      state.infOneWayOnly = false;
      state.roomCategory = 'all';
      state.roomKindFilter = 'all';
      syncSearchInputUi();
      syncUrlHashState();
      renderMainView();
    });
  }

  async function fetchHealthSnap(force = false) {
    if (!force && state.healthSnap && (Date.now() - (state.healthSnap.checkedAt || 0)) < 15000) {
      return state.healthSnap;
    }
    const t0 = performance.now();
    try {
      const res = await fetch(`${API_BASE}/health`, { cache: 'no-store' });
      const latencyMs = Math.max(1, Math.round(performance.now() - t0));
      const data = await res.json().catch(() => ({}));
      state.healthSnap = {
        ok: Boolean(res.ok && data && data.ok !== false),
        status: res.status,
        engine: data.engine || 'rust',
        version: data.version || '',
        relay: data.relay || null,
        latencyMs,
        checkedAt: Date.now(),
        error: res.ok ? null : `HTTP ${res.status}`
      };
    } catch (err) {
      state.healthSnap = {
        ok: false,
        status: 0,
        engine: '',
        version: '',
        relay: null,
        latencyMs: Math.max(1, Math.round(performance.now() - t0)),
        checkedAt: Date.now(),
        error: (err && err.message) ? err.message : '네트워크 오류'
      };
    }
    return state.healthSnap;
  }

  function renderEmptyCoachingBox({ title, hint, ctaId = '', ctaLabel = '', ctaAttr = '', guideTab = 'quickstart' }) {
    return `
      <div class="empty-state-box">
        <b>${esc(title)}</b>
        <span>${esc(hint)}</span>
        <div class="empty-state-acts">
          ${ctaLabel ? `<button type="button" class="btn sm primary" ${ctaId ? `id="${esc(ctaId)}"` : ''} ${ctaAttr}>${esc(ctaLabel)}</button>` : ''}
          <button type="button" class="btn sm ghost" data-open-guide="${esc(guideTab)}">${icoSvg('book')} 가이드 보기</button>
        </div>
      </div>`;
  }

  async function copyWithFeedback(text, btn, liveEl, toastMsg) {
    const val = String(text || '').trim();
    if (!val) return false;
    try {
      await navigator.clipboard.writeText(val);
      if (btn) {
        const orig = btn.dataset.origLabel || btn.textContent;
        btn.dataset.origLabel = orig;
        btn.textContent = '✓ 복사됨';
        btn.classList.add('is-copied');
        clearTimeout(btn._copyTimer);
        btn._copyTimer = setTimeout(() => { btn.textContent = orig; btn.classList.remove('is-copied'); }, 1800);
      }
      if (liveEl) liveEl.textContent = toastMsg || '클립보드에 복사되었습니다.';
      if (toastMsg) toast(toastMsg, 'ok');
      return true;
    } catch {
      if (liveEl) liveEl.textContent = '자동 복사를 사용할 수 없습니다. 영역을 선택해 직접 복사하세요.';
      toast('영역을 선택해 직접 복사하세요.', 'warn');
      return false;
    }
  }

  function syncUndoButtonUi() {
    const btn = document.getElementById('btnGlobalUndo');
    const stack = state.undoStack || [];
    if (!btn) return;
    if (!stack.length) {
      btn.disabled = true;
      btn.classList.remove('cyan');
      btn.classList.add('is-empty');
      btn.title = '되돌릴 변경 이력이 없습니다 (⌘Z / Ctrl+Z)';
      btn.innerHTML = '↶ <span class="uxp-undo-lbl">되돌리기</span>';
      return;
    }
    const top = stack[stack.length - 1];
    btn.disabled = false;
    btn.classList.remove('is-empty');
    btn.classList.add('cyan');
    btn.title = `되돌리기: ${top.label} (⌘Z / Ctrl+Z)`;
    btn.innerHTML = `↶ <span class="uxp-undo-lbl">되돌리기 (${stack.length})</span>`;
  }

  function expireStaleToastUndoButtons() {
    const topId = state.undoStack?.length ? state.undoStack[state.undoStack.length - 1].id : null;
    document.querySelectorAll('#toastWrap .toast-act[data-undo-entry-id]').forEach(btn => {
      if (Number(btn.dataset.undoEntryId) !== topId) {
        btn.disabled = true;
        btn.style.opacity = '0.45';
        btn.title = '이후 변경으로 만료됨';
      }
    });
  }

  function commitUndoBatch(label, items) {
    if (!Array.isArray(items) || !items.length) return null;
    if (items.length === 1) return pushUndoEntry(items[0]);
    const entry = {
      label: `${label} (${items.length}건)`,
      undo: async () => {
        const remaining = [];
        for (let i = items.length - 1; i >= 0; i--) {
          try { await items[i].undo(); } catch (e) { remaining.unshift(items[i]); }
        }
        if (remaining.length) {
          items = remaining;
          entry.label = `${label} (${remaining.length}건)`;
          throw new Error(`${remaining.length}건 복원 실패`);
        }
      }
    };
    return pushUndoEntry(entry);
  }

  function pushUndoEntry(entry) {
    entry.id = (state._undoSeq = (state._undoSeq || 0) + 1);
    state.undoStack = state.undoStack || [];
    state.undoStack.push(entry);
    if (state.undoStack.length > 20) state.undoStack.shift();
    expireStaleToastUndoButtons();
    syncUndoButtonUi();
    return entry.id;
  }

  async function runGlobalUndo(expectedId = null) {
    const stack = state.undoStack || [];
    if (!stack.length) {
      toast('되돌릴 변경 이력이 없습니다.', 'info');
      return;
    }
    const top = stack[stack.length - 1];
    if (expectedId != null && top.id !== expectedId) {
      toast('더 최신 변경이 있어 상단 되돌리기 버튼을 사용해 주세요.', 'info');
      expireStaleToastUndoButtons();
      return;
    }
    if (state._undoRunning) return;
    state._undoRunning = true;
    const entry = stack.pop();
    syncUndoButtonUi();
    try {
      await entry.undo();
      await refreshAll();
      toast(`되돌렸습니다: ${entry.label}`, 'info');
    } catch (err) {
      stack.push(entry);
      syncUndoButtonUi();
      toast(`되돌리기 실패: ${err.message || '오류'}`, 'err');
    } finally {
      state._undoRunning = false;
      expireStaleToastUndoButtons();
    }
  }

  function findTaskSnapshotForUndo(id) {
    const hit = (state.tasks || []).find(t => t.task_id === id);
    if (hit) return hit;
    if (typeof findWbsTask === 'function') {
      const w = findWbsTask(id);
      if (w) return w;
    }
    return null;
  }

  function buildAutoUndoEntry(url, method, bodyStr) {
    let body = null;
    try { body = bodyStr ? JSON.parse(bodyStr) : null; } catch { body = null; }
    if (!body || typeof body !== 'object') return null;
    const mTaskPatch = method === 'PATCH' && url.match(/^\/api\/tasks\/([^/?#]+)$/);
    if (mTaskPatch) {
      const id = decodeURIComponent(mTaskPatch[1]);
      const prev = findTaskSnapshotForUndo(id);
      if (!prev) return null;
      const rev = {};
      for (const k of Object.keys(body)) {
        if (k in prev) rev[k] = prev[k];
      }
      if (!Object.keys(rev).length) return null;
      const shortLbl = typeof fmtHumanId === 'function' ? fmtHumanId(id, 'task') : id;
      return {
        label: `${shortLbl} 속성 변경`,
        undo: () => api(url, { method: 'PATCH', body: JSON.stringify(rev), _isUndo: true })
      };
    }
    const mTaskTrans = method === 'POST' && url.match(/^\/api\/tasks\/([^/?#]+)\/transition$/);
    if (mTaskTrans) {
      const id = decodeURIComponent(mTaskTrans[1]);
      const prev = findTaskSnapshotForUndo(id);
      if (!prev || !prev.status || prev.status === body.status) return null;
      const shortLbl = typeof fmtHumanId === 'function' ? fmtHumanId(id, 'task') : id;
      return {
        label: `${shortLbl} 상태(${taskStatusKo(prev.status)}) 복원`,
        undo: async () => {
          const res = await api(url, { method: 'POST', body: JSON.stringify({ status: prev.status, actor: 'human-undo' }), _isUndo: true });
          const nextSt = (res && res.task && res.task.status) || (res && res.status) || null;
          if (nextSt && nextSt !== prev.status) throw new Error('상태 복원이 서버에 반영되지 않았습니다.');
        }
      };
    }
    const mMsPatch = method === 'PATCH' && url.match(/^\/api\/milestones\/([^/?#]+)$/);
    if (mMsPatch) {
      const id = decodeURIComponent(mMsPatch[1]);
      const msList = (state.wbs && state.wbs.milestones) || (state.overview && state.overview.milestones) || [];
      const prev = msList.find(m => m.milestone_id === id);
      if (!prev) return null;
      const rev = {};
      for (const k of Object.keys(body)) {
        if (k in prev) rev[k] = prev[k];
      }
      if (!Object.keys(rev).length) return null;
      return {
        label: `마일스톤 ${prev.title || id} 수정`,
        undo: () => api(url, { method: 'PATCH', body: JSON.stringify(rev), _isUndo: true })
      };
    }
    const mAreaPatch = method === 'PATCH' && url.match(/^\/api\/areas\/([^/?#]+)$/);
    if (mAreaPatch) {
      const id = decodeURIComponent(mAreaPatch[1]);
      const prev = (state.areas || []).find(a => a.area_id === id);
      if (!prev) return null;
      const rev = {};
      for (const k of Object.keys(body)) {
        if (k in prev) rev[k] = prev[k];
      }
      if (!Object.keys(rev).length) return null;
      return {
        label: `영역 ${prev.name || id} 수정`,
        undo: () => api(url, { method: 'PATCH', body: JSON.stringify(rev), _isUndo: true })
      };
    }
    return null;
  }

  function isVisibleOverlayEl(el) {
    if (!el || el.hidden || el.getAttribute('aria-hidden') === 'true') return false;
    if (el.closest('[hidden], [aria-hidden="true"]')) return false;
    const cs = getComputedStyle(el);
    if (cs.display === 'none' || cs.visibility === 'hidden' || cs.opacity === '0' || cs.pointerEvents === 'none') return false;
    const r = el.getBoundingClientRect();
    return r.width > 0 && r.height > 0;
  }

  function isAnyModalOrOverlayOpen() {
    const ids = ['modalBackdrop', 'cmdBackdrop', 'authOverlay', 'mobSidebarDrawer', 'mobActionSheet', 'mobMoreSheet', 'mobProjSheet', 'mobInboxSheet', 'cirInlinePopover'];
    for (const id of ids) {
      const el = document.getElementById(id);
      if (el && (el.classList.contains('open') || (!el.hidden && isVisibleOverlayEl(el)))) {
        if (isVisibleOverlayEl(el)) return true;
      }
    }
    const dialogs = document.querySelectorAll('[role="dialog"], [role="alertdialog"]');
    for (const d of dialogs) {
      if (isVisibleOverlayEl(d)) return true;
    }
    return false;
  }

  if (!window._uxpUndoBound) {
    window._uxpUndoBound = true;
    document.addEventListener('click', ev => {
      if (ev.target.closest('#btnGlobalUndo')) runGlobalUndo();
    });
    document.addEventListener('keydown', ev => {
      if (!(ev.metaKey || ev.ctrlKey) || ev.shiftKey || ev.altKey) return;
      if (String(ev.key || '').toLowerCase() !== 'z') return;
      const ae = document.activeElement;
      if (ae && (ae.tagName === 'INPUT' || ae.tagName === 'TEXTAREA' || ae.tagName === 'SELECT' || ae.isContentEditable)) return;
      if (isAnyModalOrOverlayOpen()) return;
      if (state.undoStack && state.undoStack.length) {
        ev.preventDefault();
        runGlobalUndo();
      }
    });
  }

  async function api(url, opts = {}) {
    const isUndo = Boolean(opts && opts._isUndo);
    const undoCollector = Array.isArray(opts && opts._undoCollector) ? opts._undoCollector : null;
    const fetchOpts = { ...opts };
    delete fetchOpts._isUndo;
    delete fetchOpts._undoCollector;
    const method = String(fetchOpts.method || 'GET').toUpperCase();
    const pendingUndo = (!isUndo && (method === 'PATCH' || method === 'POST'))
      ? buildAutoUndoEntry(url, method, fetchOpts.body)
      : null;
    const res = await fetch(`${API_BASE}${url}`, {
      credentials: 'include',
      ...fetchOpts,
      headers: { 'Content-Type': 'application/json', ...(fetchOpts.headers || {}) }
    });
    const text = await res.text();
    let data = {};
    try { data = text ? JSON.parse(text) : {}; } catch { data = { raw: text }; }
    if (res.status === 401 && state.auth && state.auth.auth_mode !== 'none') {
      handleUnauthorized();
    }
    if (!res.ok) {
      const err = new Error(data.error || `HTTP ${res.status}`);
      err.status = res.status;
      throw err;
    }
    if (pendingUndo) {
      if (undoCollector) {
        undoCollector.push(pendingUndo);
      } else {
        const uid = pushUndoEntry(pendingUndo);
        if (data && typeof data === 'object') {
          try { Object.defineProperty(data, '_undoEntryId', { value: uid, enumerable: false, configurable: true }); } catch {}
        }
      }
    }
    return data;
  }

  function activeProjectIdFallback() {
    if (state.projectId) return state.projectId;
    const first = state.projects.find(p => p.status === 'active') || state.projects[0];
    return first ? first.project_id : '';
  }

  function statusBadge(st) {
    const map = {
      done: ['ok', '완료'],
      human_closed: ['ok', '사람이 마감'],
      verified: ['cyan', '검증됨'],
      running: ['indigo', '실행중'],
      verifying: ['violet', '검증중'],
      blocked: ['danger', '차단'],
      failed: ['danger', '실패'],
      queued: ['', '대기'],
      assigned: ['', '할당'],
      planned: ['', '예정'],
      active: ['ok', '진행중'],
      at_risk: ['warn', '위험'],
      cancelled: ['', '취소'],
      paused: ['warn', '일시중지'],
      archived: ['', '보관']
    };
    const [cls, lbl] = map[st] || ['', st || '-'];
    return `<span class="badge ${cls}">${esc(lbl)}</span>`;
  }
