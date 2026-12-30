
  // =========================================================
  // 우측 고정 인스펙터 & 피드
  // =========================================================
  function getPlnPeekMode(){
      let m = null;
      try{ m = localStorage.getItem('pt.insp.peekMode'); }catch(e){}
      return ['side','modal','full'].includes(m) ? m : 'side';
    }
    function setPlnPeekMode(mode){
      if (!['side','modal','full'].includes(mode)) return;
      try{ localStorage.setItem('pt.insp.peekMode', mode); }catch(e){}
      if (mode === 'modal' || mode === 'full') setDesktopInspOpen(true);
      applyPlnPeekMode();
    }
    function applyPlnPeekMode(){
      const insp = document.getElementById('rightInspector');
      const mode = getPlnPeekMode();
      if (insp){
        insp.classList.remove('pln-peek-modal','pln-peek-full');
        if (!isMobileViewport() && state.selected){
          if (mode === 'modal') insp.classList.add('pln-peek-modal');
          if (mode === 'full') insp.classList.add('pln-peek-full');
        }
      }
      document.querySelectorAll('[data-pln-peek]').forEach(btn=>{
        const on = btn.getAttribute('data-pln-peek') === mode;
        btn.classList.toggle('active', on);
        btn.setAttribute('aria-pressed', on ? 'true' : 'false');
      });
    }
    async function cyclePlnInspector(delta){
      const tab = state.tab;
      let list = [];
      const idOf = it => {
        if (!it) return '';
        if (tab === 'tasks') return it.task_id || '';
        if (tab === 'portfolio') return it.project_id || '';
        if (tab === 'inflight') return it.id ? `INF:${it.id}` : '';
        if (tab === 'threads') return it.thread_id || '';
        if (tab === 'areas') return it.area_id || '';
        if (tab === 'wbs') return it.milestone_id || '';
        return it.id || '';
      };
      if (tab === 'tasks') list = state.tasks || [];
      else if (tab === 'portfolio') list = state.projects || [];
      else if (tab === 'inflight') list = ((state.inflight && state.inflight.sections) || []).flatMap(s=>s.items || []);
      else if (tab === 'threads') list = state.threads || [];
      else if (tab === 'areas') list = state.areas || [];
      else if (tab === 'wbs') list = (state.wbs && state.wbs.milestones) || [];
      if (!list.length) return;
      const curId = String((state.selected && state.selected.id) || '');
      const cur = list.findIndex(it => String(idOf(it)) === curId);
      const next = cur < 0 ? 0 : (cur + delta + list.length) % list.length;
      const item = list[next];
      if (!item || !idOf(item)) return;
      if (tab === 'tasks') await openTaskInspector(item);
      else if (tab === 'portfolio') openProjectInspector(item);
      else if (tab === 'inflight') await openInflightInspector(item);
      else if (tab === 'threads') await openThreadInspector(item.thread_id);
      else if (tab === 'areas') openAreaInspector(item);
      else if (tab === 'wbs') openMilestoneInspector(item);
    }
    function closeInspMoreMenu(restoreFocus = false) {
      const pop = document.getElementById('inspMorePopover');
      const btn = document.getElementById('btnInspMoreMenu');
      if (pop) pop.hidden = true;
      if (btn) btn.setAttribute('aria-expanded', 'false');
      if (restoreFocus && btn && btn.isConnected) {
        try { btn.focus(); } catch {}
      }
    }

    function inspKvRowHtml(label, valueHtml) {
      return `<div class="insp-kv-row" style="display:flex;align-items:center;justify-content:space-between;gap:12px;padding:8px 0;border-bottom:1px solid var(--border);font-size:12.5px;min-width:0"><span style="color:var(--soft);flex-shrink:0">${esc(label)}</span><div style="text-align:right;min-width:0;display:flex;align-items:center;justify-content:flex-end;gap:6px;flex-wrap:wrap;color:var(--text)">${valueHtml}</div></div>`;
    }

    function ensureInspActionFooter() {
      const insp = document.getElementById('rightInspector');
      if (!insp) return null;
      let foot = document.getElementById('inspActionFooter');
      if (!foot) {
        foot = document.createElement('div');
        foot.id = 'inspActionFooter';
        foot.className = 'insp-action-footer';
        foot.hidden = true;
        foot.style.cssText = 'padding:10px 12px;border-top:1px solid var(--border);background:var(--panel, var(--surface));flex-shrink:0;display:flex;flex-direction:column;gap:6px';
        const qForm = document.getElementById('inspQuickForm');
        if (qForm && qForm.parentNode === insp) insp.insertBefore(foot, qForm);
        else insp.appendChild(foot);
      }
      return foot;
    }

    function setInspActionFooter(cfg, selObj = null) {
      const foot = ensureInspActionFooter();
      const qForm = document.getElementById('inspQuickForm');
      const mobQb = document.getElementById('mobInspQuickBar');
      const supportsComment = Boolean(selObj && ['thread', 'inflight', 'milestone'].includes(selObj.type));
      if (!foot) {
        if (qForm) {
          qForm.hidden = !supportsComment;
          qForm.style.display = supportsComment ? '' : 'none';
        }
        return;
      }
      if (!cfg) {
        foot.hidden = true;
        foot.style.display = 'none';
        foot.innerHTML = '';
        if (qForm) {
          qForm.hidden = !supportsComment;
          qForm.style.display = supportsComment ? '' : 'none';
        }
        if (mobQb) mobQb.style.display = '';
        return;
      }
      if (qForm) {
        qForm.hidden = true;
        qForm.style.display = 'none';
      }
      if (mobQb) mobQb.style.display = 'none';
      foot.hidden = false;
      foot.style.display = 'flex';
      if (cfg.kind === 'blocked') {
        foot.innerHTML = `
          <div style="display:flex;gap:6px;align-items:center;width:100%">
            <input type="text" id="inspFootUnblockInp" class="f-input" maxlength="500" placeholder="답변을 한 줄 적어 주세요" aria-label="막힘 풀기 답변" autocomplete="off" style="flex:1;min-width:0;min-height:38px">
            <button type="button" class="btn sm primary" id="btnInspFootPrimary" style="min-height:38px;white-space:nowrap">풀어 주기</button>
          </div>
          <div id="inspFootErr" class="pt-inline-err" role="alert" hidden></div>`;
        const inp = document.getElementById('inspFootUnblockInp');
        const btn = document.getElementById('btnInspFootPrimary');
        const err = document.getElementById('inspFootErr');
        const topInp = document.getElementById('inspTopUnblockInp');
        if (inp && topInp) {
          inp.value = topInp.value;
          inp.addEventListener('input', () => {
            if (topInp.isConnected) topInp.value = inp.value;
            if (err) { err.textContent = ''; err.hidden = true; }
          });
        }
        const submit = async () => {
          const val = String((inp && inp.value) || (topInp && topInp.value) || '').trim();
          if (err) { err.textContent = ''; err.hidden = true; }
          if (btn) btn.disabled = true;
          try {
            await cfg.onAction(val);
          } catch (e) {
            if (err) { err.textContent = String((e && e.message) || '처리에 실패했어요.'); err.hidden = false; }
            if (btn && btn.isConnected) btn.disabled = false;
          }
        };
        btn?.addEventListener('click', submit);
        inp?.addEventListener('keydown', ev => {
          const ime = (typeof isImeComposing === 'function') ? isImeComposing(ev) : Boolean(ev && (ev.isComposing || ev.keyCode === 229 || ev.which === 229));
          if (ime) return;
          if (ev.key === 'Enter') { ev.preventDefault(); submit(); }
        });
      } else {
        const cls = cfg.tone === 'danger' ? 'danger' : 'primary';
        foot.innerHTML = `<button type="button" class="btn sm ${cls}" id="btnInspFootPrimary" style="width:100%;min-height:42px;justify-content:center">${esc(cfg.label)}</button>`;
        const btn = document.getElementById('btnInspFootPrimary');
        btn?.addEventListener('click', async () => {
          btn.disabled = true;
          try { await cfg.onAction(); }
          catch (e) { toast(String((e && e.message) || '처리에 실패했어요.'), 'err'); }
          finally { if (btn && btn.isConnected) btn.disabled = false; }
        });
      }
    }

    function renderInspMoreMenuItems(selObj) {
      const mode = getPlnPeekMode();
      const parts = [
        `<button type="button" class="btn sm ghost" role="menuitem" data-insp-more-act="prev" style="justify-content:flex-start;width:100%">↑ 이전 항목</button>`,
        `<button type="button" class="btn sm ghost" role="menuitem" data-insp-more-act="next" style="justify-content:flex-start;width:100%">↓ 다음 항목</button>`,
        `<div style="border-top:1px solid var(--border);margin:4px 0"></div>`,
        `<div style="font-size:10.5px;color:var(--soft);padding:2px 8px">보기 방식</div>`,
        `<button type="button" class="btn sm ghost" role="menuitem" data-insp-more-peek="side" style="justify-content:space-between;width:100%">사이드 패널${mode === 'side' ? ' ✓' : ''}</button>`,
        `<button type="button" class="btn sm ghost" role="menuitem" data-insp-more-peek="modal" style="justify-content:space-between;width:100%">중앙 모달${mode === 'modal' ? ' ✓' : ''}</button>`,
        `<button type="button" class="btn sm ghost" role="menuitem" data-insp-more-peek="full" style="justify-content:space-between;width:100%">전체화면${mode === 'full' ? ' ✓' : ''}</button>`,
        `<div style="border-top:1px solid var(--border);margin:4px 0"></div>`,
        `<button type="button" class="btn sm ghost" role="menuitem" data-insp-more-act="copy-id" style="justify-content:flex-start;width:100%">ID 복사</button>`,
        `<button type="button" class="btn sm ghost" role="menuitem" data-insp-more-act="summary" style="justify-content:flex-start;width:100%">기본 요약으로</button>`,
      ];
      if (selObj && selObj.type === 'task' && selObj.data) {
        const tk = selObj.data;
        const curSt = String(tk.status || '').trim().toLowerCase();
        const isCancelled = curSt === 'cancelled';
        const statusChoices = [
          ['queued', '할 일'],
          ['running', '하는 중'],
          ['verifying', '검증 중'],
          ['blocked', '막힘'],
          ['done', '완료'],
        ];
        parts.push(`<div style="border-top:1px solid var(--border);margin:4px 0"></div>`);
        parts.push(`<div style="font-size:10.5px;color:var(--soft);padding:2px 8px">상태 바꾸기</div>`);
        statusChoices.forEach(([stKey, stLbl]) => {
          parts.push(`<button type="button" class="btn sm ghost" role="menuitem" data-insp-more-status="${stKey}" style="justify-content:space-between;width:100%">${stLbl}${curSt === stKey ? ' ✓' : ''}</button>`);
        });
        parts.push(`<div style="border-top:1px solid var(--border);margin:4px 0"></div>`);
        parts.push(
          isCancelled
            ? `<button type="button" class="btn sm ghost" role="menuitem" data-insp-more-act="restore-task" style="justify-content:flex-start;width:100%">다시 살리기</button>`
            : `<button type="button" class="btn sm ghost" role="menuitem" data-insp-more-act="archive-task" style="justify-content:flex-start;width:100%;color:var(--red)">안 하기로 (보관)</button>`
        );
      }
      return parts.join('');
    }

    function ensureInspHeaderSimplification(selObj) {
      // [1-07]: Keep only 3 clean top controls — 링크 복사 · ⋯ menu · 닫기
      const hideIds = ['btnInspPrev', 'btnInspNext', 'btnInspCopyId', 'btnClearInsp'];
      hideIds.forEach(id => {
        const node = document.getElementById(id);
        if (node) { node.hidden = true; node.style.display = 'none'; }
      });
      document.querySelectorAll('#inspHeadActs .pln-peek-bar').forEach(bar => {
        bar.hidden = true;
        bar.style.display = 'none';
      });
      const copyLinkBtn = document.getElementById('btnInspCopyLink');
      if (copyLinkBtn) {
        copyLinkBtn.textContent = '링크 복사';
        copyLinkBtn.className = 'btn xs ghost';
        copyLinkBtn.title = '딥링크 복사';
        copyLinkBtn.setAttribute('aria-label', '링크 복사');
      }
      const headActs = document.getElementById('inspHeadActs');
      if (!headActs) return;
      let moreWrap = document.getElementById('inspMoreWrap');
      if (!moreWrap) {
        moreWrap = document.createElement('div');
        moreWrap.id = 'inspMoreWrap';
        moreWrap.style.cssText = 'position:relative;display:inline-flex;align-items:center';
        moreWrap.innerHTML = `
          <button type="button" class="btn xs ghost" id="btnInspMoreMenu" aria-haspopup="menu" aria-expanded="false" aria-label="더보기 메뉴" title="더보기">⋯</button>
          <div id="inspMorePopover" role="menu" aria-label="인스펙터 메뉴" hidden style="position:absolute;right:0;top:calc(100% + 4px);z-index:60;min-width:164px;background:var(--panel, var(--surface));border:1px solid var(--border);border-radius:10px;padding:4px;box-shadow:0 10px 28px rgba(0,0,0,0.18);display:flex;flex-direction:column;gap:2px"></div>`;
        headActs.appendChild(moreWrap);
        const trigger = document.getElementById('btnInspMoreMenu');
        const pop = document.getElementById('inspMorePopover');
        trigger?.addEventListener('click', ev => {
          ev.preventDefault();
          ev.stopPropagation();
          if (!pop) return;
          const willOpen = pop.hidden;
          if (willOpen) {
            pop.innerHTML = renderInspMoreMenuItems(state.selected);
            pop.hidden = false;
            trigger.setAttribute('aria-expanded', 'true');
            bindInspMorePopoverActions(pop);
            pop.querySelector('[role="menuitem"]')?.focus();
          } else {
            closeInspMoreMenu(false);
          }
        });
        pop?.addEventListener('keydown', ev => {
          if (ev.key === 'Escape') {
            ev.preventDefault();
            ev.stopPropagation();
            closeInspMoreMenu(true);
          }
        });
        document.addEventListener('click', ev => {
          if (!ev.target || typeof ev.target.closest !== 'function') return;
          if (!ev.target.closest('#inspMoreWrap')) closeInspMoreMenu(false);
        });
      }
      moreWrap.hidden = !selObj;
    }

    function bindInspMorePopoverActions(pop) {
      if (!pop) return;
      pop.querySelectorAll('[data-insp-more-peek]').forEach(btn => btn.addEventListener('click', () => {
        setPlnPeekMode(btn.dataset.inspMorePeek);
        closeInspMoreMenu(true);
      }));
      pop.querySelectorAll('[data-insp-more-act]').forEach(btn => btn.addEventListener('click', async () => {
        const act = btn.dataset.inspMoreAct;
        closeInspMoreMenu(false);
        if (act === 'prev') await cyclePlnInspector(-1);
        else if (act === 'next') await cyclePlnInspector(1);
        else if (act === 'copy-id') document.getElementById('btnInspCopyId')?.click();
        else if (act === 'summary') renderDefaultInspector();
        else if (act === 'archive-task' && state.selected?.type === 'task' && state.selected.data) {
          if (typeof openCancelTaskModal === 'function') {
            openCancelTaskModal(state.selected.data, {
              onDone: async () => {
                const fresh = (state.tasks || []).find(x => x.task_id === state.selected.id);
                if (fresh) await openTaskInspector(fresh);
              }
            });
          }
        } else if (act === 'restore-task' && state.selected?.type === 'task' && state.selected.data) {
          try {
            await api(`/api/tasks/${encodeURIComponent(state.selected.id)}/transition`, {
              method: 'POST',
              body: JSON.stringify({ status: 'queued', actor: 'human' })
            });
            toast('할일을 대기 목록으로 다시 살렸어요.', 'ok');
            await refreshAll();
            const fresh = (state.tasks || []).find(x => x.task_id === state.selected.id);
            if (fresh) await openTaskInspector(fresh);
          } catch (err) { toast(String((err && err.message) || '다시 살리지 못했어요.'), 'err'); }
        }
      }));
      pop.querySelectorAll('[data-insp-more-status]').forEach(btn => btn.addEventListener('click', async () => {
        const targetStatus = btn.dataset.inspMoreStatus;
        const tk = state.selected && state.selected.type === 'task' ? state.selected.data : null;
        closeInspMoreMenu(false);
        if (!tk || !targetStatus) return;
        if (targetStatus === 'blocked') {
          const reason = window.prompt('막힌 까닭을 한 줄 적어 주세요 (선택)', '') || '';
          try {
            const r = await api(`/api/tasks/${encodeURIComponent(tk.task_id)}/transition`, {
              method: 'POST',
              body: JSON.stringify({ status: 'blocked', actor: 'human', close_reason: reason.trim() || undefined })
            });
            toast('상태를 막힘으로 바꿨어요.', 'ok', undoToastAction(r?._undoEntryId));
            await refreshAll();
            const fresh = (state.tasks || []).find(x => x.task_id === tk.task_id);
            if (fresh) await openTaskInspector(fresh);
          } catch (err) { toast(String((err && err.message) || '상태를 바꾸지 못했어요.'), 'err'); }
          return;
        }
        try {
          if (targetStatus === 'running' && typeof transitionTaskWithAssigneeGuard === 'function') {
            await transitionTaskWithAssigneeGuard(tk, 'running', {
              onNeedAssignee: () => {
                toast('누가 할지 먼저 정해 주세요.', 'info');
                document.getElementById('taskReassignSel')?.focus();
              },
              onSuccess: async res => {
                toast('상태를 하는 중으로 바꿨어요.', 'ok', undoToastAction(res?._undoEntryId));
                await refreshAll();
                const fresh = (state.tasks || []).find(x => x.task_id === tk.task_id);
                if (fresh) await openTaskInspector(fresh);
              }
            });
          } else {
            const r = await api(`/api/tasks/${encodeURIComponent(tk.task_id)}/transition`, {
              method: 'POST',
              body: JSON.stringify({ status: targetStatus, actor: 'human' })
            });
            const koLbl = { queued: '할 일', running: '하는 중', verifying: '검증 중', done: '완료' }[targetStatus] || targetStatus;
            toast(`상태를 '${koLbl}'(으)로 바꿨어요.`, 'ok', undoToastAction(r?._undoEntryId));
            await refreshAll();
            const fresh = (state.tasks || []).find(x => x.task_id === tk.task_id);
            if (fresh) await openTaskInspector(fresh);
          }
        } catch (err) { toast(String((err && err.message) || '상태를 바꾸지 못했어요.'), 'err'); }
      }));
    }

    function ensurePlnPeekBindings(){
      if (window._plnPeekBound) return;
      window._plnPeekBound = true;
      document.querySelectorAll('[data-pln-peek]').forEach(btn=>{
        btn.addEventListener('click', ()=>setPlnPeekMode(btn.getAttribute('data-pln-peek')));
      });
      const prev = document.getElementById('btnInspPrev');
      if (prev) prev.addEventListener('click', ()=>cyclePlnInspector(-1));
      const nextBtn = document.getElementById('btnInspNext');
      if (nextBtn) nextBtn.addEventListener('click', ()=>cyclePlnInspector(1));
      const clearBtn = document.getElementById('btnClearInsp');
      if (clearBtn) clearBtn.addEventListener('click', ()=>setPlnPeekMode('side'));
      window.addEventListener('keydown', (e)=>{
        const ime = (typeof isImeComposing === "function") ? isImeComposing(e) : Boolean(e && (e.isComposing || e.keyCode === 229 || e.which === 229));
        if (ime) return;
        if (e.key === 'Escape' && !isMobileViewport() && getPlnPeekMode() !== 'side') setPlnPeekMode('side');
      });
    }
    function setInspector(eyebrow, title, html, selObj = null, fromHistory = false) {
    state.inspHistory = state.inspHistory || [];
    if (!fromHistory && !state._navigatingBack && state.selected && selObj && (state.selected.type !== selObj.type || state.selected.id !== selObj.id)) {
      state.inspHistory.push(state.selected);
      if (state.inspHistory.length > 12) state.inspHistory.shift();
    }
    state.selected = selObj;
    state.inspMode = 'inspector';
    closeInspMoreMenu(false);
    document.querySelectorAll('#inspModeSwitch button').forEach(b => b.classList.toggle('active', b.dataset.inspMode === 'inspector'));
    document.getElementById('inspEyebrow').textContent = eyebrow;
    document.getElementById('inspTitle').textContent = title;
    document.getElementById('inspBody').innerHTML = html;
    const backBtn = document.getElementById('btnInspBack');
    if (backBtn) backBtn.hidden = state.inspHistory.length === 0;
    const headActs = document.getElementById('inspHeadActs');
    if (headActs) headActs.hidden = !selObj;
    setInspActionFooter(null, selObj);
    updateMobInspQuickBar(selObj);
    bindInspCommonEvents();
    ensurePlnPeekBindings();
    ensureInspHeaderSimplification(selObj);
    applyPlnPeekMode();
    if (!isMobileViewport() && !state._autoSelecting && selObj) {
      setDesktopInspOpen(true);
    }
    if (isMobileViewport() && !state._autoSelecting && selObj) {
      openMobInspectorSheet();
    }
    updateBreadcrumb();
  }

  async function navigateInspectorBack() {
    state.inspHistory = state.inspHistory || [];
    const prev = state.inspHistory.pop();
    if (!prev) return;
    state._navigatingBack = true;
    try {
      if (prev.type === 'project' && prev.data) openProjectInspector(prev.data);
      else if (prev.type === 'milestone' && prev.data) openMilestoneInspector(prev.data);
      else if (prev.type === 'task' && prev.data) await openTaskInspector(prev.data);
      else if (prev.type === 'area' && prev.data) openAreaInspector(prev.data);
      else if (prev.type === 'thread') await openThreadInspector(prev.id);
      else if (prev.type === 'device' && prev.data) openDeviceInspector(prev.data);
      else if (prev.type === 'person' && prev.data) openPersonInspector(prev.data);
      else if (prev.type === 'inflight' && prev.data) await openInflightInspector(prev.data);
      else renderDefaultInspector();
    } finally {
      state._navigatingBack = false;
      const backBtn = document.getElementById('btnInspBack');
      if (backBtn) backBtn.hidden = state.inspHistory.length === 0;
    }
  }

  function renderDefaultInspector() {
    const kpi = state.overview?.kpi || {};
    const prevAuto = state._autoSelecting;
    state._autoSelecting = true;
    try {
      const needNow = Number(kpi.inbox_count || 0) + Number(kpi.drift_count || 0);
      const msLate = Number(kpi.late_milestones || 0);
      const msRisk = Number(kpi.at_risk_milestones ?? kpi.at_risk ?? 0);
      const hubDev = summarizeDevicePresence(state.devices, kpi);
      const stuckCntRaw = kpi.stuck_tasks ?? kpi.quiet_tasks ?? state.overview?.counts?.stuck_tasks ?? state.overview?.counts?.quiet_tasks;
      const hubStuck = (stuckCntRaw !== undefined && stuckCntRaw !== null && Number.isFinite(Number(stuckCntRaw)))
        ? Math.max(0, Math.floor(Number(stuckCntRaw)))
        : resolveStuckTasks(state.tasks, state.overview).length;
      setInspector('관제 요약', '지금 확인할 현황', `
        <div class="insp-sec">
          <h4>핵심 지표</h4>
          <div class="mini-4" style="grid-template-columns:repeat(2,1fr)">
            <div class="mini-cell"><b class="tabular-nums">${kpi.done || 0}/${kpi.total || 0}</b><span>완료 할일 (${kpi.pct || 0}%)</span></div>
            <div class="mini-cell"><b class="tabular-nums">${kpi.inbox_count || 0}</b><span>확인할 일</span></div>
            <div class="mini-cell"><b class="tabular-nums">${hubDev.online}/${hubDev.total}</b><span>켜진 컴퓨터</span></div>
            <div class="mini-cell"><b class="tabular-nums">${kpi.drift_count || 0}</b><span>커밋 늦음</span></div>
            ${hubDev.quiet > 0 ? `<div class="mini-cell"><b class="tabular-nums">${hubDev.quiet}</b><span>신호 없음</span></div>` : ''}
            ${hubStuck > 0 ? `<div class="mini-cell"><b class="tabular-nums">${hubStuck}</b><span>신호 없음 할일</span></div>` : ''}
            ${(msLate > 0 || msRisk > 0) ? `<div class="mini-cell"><b class="tabular-nums">${msLate}</b><span>늦은 목표</span></div><div class="mini-cell"><b class="tabular-nums">${msRisk}</b><span>늦어질 수 있음</span></div>` : ''}
          </div>
          <button type="button" class="btn sm primary" id="btnOverviewQuickCta" style="width:100%;margin-top:4px">${needNow > 0 ? `확인 필요 항목 보기 (${needNow}건) →` : '+ 새 할일 등록'}</button>
        </div>
        <div class="muted" style="font-size:12px;line-height:1.5">좌측 WBS·할일·PR·논의·장치 항목을 선택하면 상세 편집과 실시간 이력이 이곳에 표시됩니다.</div>
      `, null);
      document.getElementById('btnOverviewQuickCta')?.addEventListener('click', () => {
        if (needNow > 0) switchTab('threads');
        else openAddTaskModal(null);
      });
    } finally {
      state._autoSelecting = prevAuto;
    }
  }

  // =========================================================
  // v0.2.8: 통일된 상단 요약 카드 · 양방향 크로스 링크 · 번호 복사 · 중복 제거
  // (데스크톱 1440px · 모바일 390px 공통 표시)
  // =========================================================
  function mobReadFirstCell(label, valueHtml, full = false) {
    return `<div class="mob-rf-cell${full ? ' is-full' : ''}"><span>${esc(label)}</span><b>${valueHtml}</b></div>`;
  }

  // =========================================================
  // v0.2.8: Item 6/8/9 공용 도우미 (PR 병합 가능 여부 · GitHub URL 검증 · 다시 맡기기 · 컴퓨터 할일 집계)
  // =========================================================
  function safeGithubPrUrl(raw) {
    const href = safeHttpUrl(raw);
    if (!href) return '';
    try {
      const u = new URL(href);
      if (u.protocol === 'https:' && u.hostname === 'github.com' && /^\/[^/]+\/[^/]+\/pull\/\d+(?:\/|$)/.test(u.pathname)) {
        return u.href;
      }
    } catch {}
    return '';
  }

  function isMergedPrItem(it, secKey = '') {
    if (!it || typeof it !== 'object') return false;
    const st = String(it.status || '').trim().toLowerCase();
    const prSt = String(it.pr_state || '').trim().toLowerCase();
    const sk = String(secKey || it.section || it._secKey || '').trim().toLowerCase();
    if (st === 'merged' || prSt === 'merged' || it.merged === true || Boolean(it.merged_at)) return true;
    return sk === 'landed' || sk === 'shipped';
  }

  function isPrMergeReady(it, secKey = '') {
    if (!it || typeof it !== 'object') return false;
    const sk = String(secKey || it.section || it._secKey || '').trim().toLowerCase();
    if (isMergedPrItem(it, sk) || sk === 'shipping') return false;
    const ci = String(it.ci_status || '').trim().toLowerCase();
    const st = String(it.status || '').trim().toLowerCase();
    if (ci === 'failing' || st === 'blocked' || sk === 'failing') return false;
    const ms = String(it.mergeable_state || '').trim().toLowerCase();
    if (ms === 'dirty') return false;
    if (sk === 'merge_queue' || sk === 'ready_review' || sk === 'to_approve') return true;
    const ciPass = ci === 'passing' || ci === 'passed' || ci === 'success';
    if (ciPass && ms === 'clean') return true;
    const reason = String(it.need_you_reason || '');
    if (it.need_you && (ciPass || /병합|머지|승인\s*대기/.test(reason))) return true;
    return false;
  }

  function ptDevicePresenceDisplay(d, nowMs = Date.now()) {
    const dp = devicePresenceMeta(d, nowMs);
    if (dp.presence === 'online') return { ...dp, lbl: '켜짐', quiet: false };
    if (dp.presence === 'slow') return { ...dp, lbl: '신호 느림', quiet: false };
    if (dp.presence === 'silent') {
      const lbl = dp.silentMinutes !== null ? `${dp.silentMinutes}분째 신호 없음` : '신호 없음';
      return { ...dp, lbl, quiet: true };
    }
    if (dp.presence === 'revoked') return { ...dp, lbl: '해지됨', quiet: false };
    return { ...dp, lbl: '신호 없음', quiet: true };
  }

  function getDeviceAssignedTasks(d) {
    if (!d || !d.host_id) return [];
    const members = Array.isArray(d.members) ? d.members : [];
    const memberIds = new Set();
    members.forEach(m => {
      if (!m) return;
      if (m.peer_id) memberIds.add(String(m.peer_id).trim());
      if (m.agent_id) memberIds.add(String(m.agent_id).trim());
    });
    return inspSortTasksByUrgency(
      (state.tasks || []).filter(t => {
        if (!t || isHumanAssignedTask(t)) return false;
        const thost = String(t.assignee_host || t.host_id || '').trim();
        const taid = String(t.assignee_id || '').trim();
        return (thost && thost === d.host_id) || (taid && memberIds.has(taid));
      })
    );
  }

  function getActiveDeviceTasks(d) {
    return getDeviceAssignedTasks(d).filter(t => !isTaskProgressDoneStatus(t.status) && t.status !== 'cancelled');
  }

  function getOnlineReassignAgents(projectId = '', opts = {}) {
    const excludeHostId = String(opts.excludeHostId || '').trim();
    const list = [];
    const seen = new Set();
    const devices = Array.isArray(state.devices) ? state.devices : [];
    const participantPeers = new Set(
      (Array.isArray(state.projectParticipants) ? state.projectParticipants : [])
        .filter(p => !projectId || !p.project_id || p.project_id === projectId)
        .map(p => String(p.peer_id || '').trim())
        .filter(Boolean)
    );
    devices.forEach(d => {
      if (!d || isDeviceRevoked(d)) return;
      if (excludeHostId && d.host_id === excludeHostId) return;
      const dp = ptDevicePresenceDisplay(d);
      if (dp.presence !== 'online' && dp.presence !== 'slow') return;
      const devLabel = String(d.display_name || '컴퓨터').trim();
      const statusTxt = dp.presence === 'online' ? '켜짐' : '신호 느림';
      (Array.isArray(d.members) ? d.members : []).forEach(m => {
        const peerId = String((m && m.peer_id) || '').trim();
        if (!peerId || seen.has(peerId)) return;
        seen.add(peerId);
        const roleTxt = m.role ? humanRoleLabel(m.role) : '';
        const baseName = String(m.display_name || '').trim();
        const cleanName = (baseName && !/^mcp-/i.test(baseName)) ? baseName : (roleTxt || '에이전트');
        list.push({
          value: `agent:${peerId}`,
          peer_id: peerId,
          label: cleanName,
          sub: `${devLabel} · ${statusTxt}`,
          inProject: participantPeers.size === 0 || participantPeers.has(peerId),
          online: dp.presence === 'online',
        });
      });
    });
    list.sort((a, b) => Number(b.online) - Number(a.online) || Number(b.inProject) - Number(a.inProject) || a.label.localeCompare(b.label, 'ko'));
    return list;
  }

  function buildReassignTargetOptionsHtml(projectId = '', selectedValue = '', opts = {}) {
    const cur = String(selectedValue || '').trim();
    const agents = getOnlineReassignAgents(projectId, { excludeHostId: opts.excludeHostId });
    const humans = getActiveHumanPeople(projectId).filter(h => h && h.status !== 'removed');
    const blankLabel = opts.blankLabel || '아무나 (담당 비우기)';
    const curMatched = !cur || agents.some(a => a.value === cur) || humans.some(h => h.value === cur);
    const keepCurrentFallback = (opts.preserveCurrent && cur && !curMatched)
      ? `<option value="${esc(cur)}" selected>${esc(resolvePeerDisplayName(cur.replace(/^(human|agent):/, '')))} (현재 담당)</option>`
      : '';
    const agentOpts = agents.map(a => `<option value="${esc(a.value)}" ${cur === a.value ? 'selected' : ''}>${esc(a.label)} (${esc(a.sub)})</option>`).join('');
    const humanOpts = humans.map(h => {
      const cleanName = h.person_id === 'owner' ? '대표' : String(h.label || '팀원').replace(/^PER-[^\s]+/i, '팀원').trim();
      return `<option value="${esc(h.value)}" ${cur === h.value ? 'selected' : ''}>${esc(cleanName)}${h.person_id === 'owner' ? ' · 주인' : ''}</option>`;
    }).join('');
    return [
      `<option value="" ${!cur || (!opts.preserveCurrent && !curMatched) ? 'selected' : ''}>${esc(blankLabel)}</option>`,
      keepCurrentFallback,
      agentOpts ? `<optgroup label="신호 있는 에이전트 · 컴퓨터">${agentOpts}</optgroup>` : '',
      humanOpts ? `<optgroup label="사람">${humanOpts}</optgroup>` : '',
    ].join('');
  }

  function resolveHandoffPersonName(personId) {
    const pid = String(personId || '').trim();
    if (!pid) return '팀원';
    if (pid === 'owner') return '대표';
    const raw = String(lookupPersonDisplayName(pid) || '').trim();
    const cleaned = raw.replace(/\s*님\s*$/, '').trim();
    if (!cleaned || /^PER-/i.test(cleaned)) return '팀원';
    return cleaned;
  }

  async function assignTaskToTarget(task, rawTargetValue) {
    if (!task || !task.task_id) throw new Error('할일을 찾을 수 없습니다.');
    const payload = buildAssigneePatchPayload(rawTargetValue);
    if (task.version !== undefined && task.version !== null && Number.isFinite(Number(task.version))) {
      payload.expected_version = Number(task.version);
    }
    return api(`/api/tasks/${encodeURIComponent(task.task_id)}`, {
      method: 'PATCH',
      body: JSON.stringify(payload),
    });
  }

  function inspRefBtnHtml(kind, id, label, opts = {}) {
    const k = String(kind || '').trim();
    const rawId = String(id ?? '').trim();
    const text = String(label || '').trim();
    if (!k || !rawId || !text) return '';
    const cls = `insp-ref-btn${opts.inline ? ' is-inline' : ''}${opts.cls ? ` ${opts.cls}` : ''}`;
    const title = opts.title || `${text} 열기`;
    return `<button type="button" class="${esc(cls)}" data-ref="${esc(`${k}:${rawId}`)}" title="${esc(title)}"><span class="insp-ref-txt">${esc(text)}</span></button>`;
  }

  function inspIdCopyBarHtml(rawId, label = '번호 복사') {
    const id = String(rawId ?? '').trim();
    if (!id) return '';
    return `<div class="insp-id-copy-bar"><button type="button" class="insp-id-copy-btn" data-copy-raw-id="${esc(id)}" title="원본 번호 복사">${f4Icon('clipboard', 11)} ${esc(label)}</button></div>`;
  }

  function inspFindAllMilestones() {
    const seen = new Set();
    const out = [];
    const lists = [state.wbs && Array.isArray(state.wbs.milestones) ? state.wbs.milestones : [], Array.isArray(state.milestones) ? state.milestones : []];
    for (const list of lists) {
      for (const m of list) {
        if (!m || !m.milestone_id || seen.has(m.milestone_id)) continue;
        seen.add(m.milestone_id);
        out.push(m);
      }
    }
    return out;
  }

  function inspFindDeviceForAgent(agentOrPeerId, task = null) {
    const devices = Array.isArray(state.devices) ? state.devices : [];
    const hostHint = String((task && (task.assignee_host || task.host_id)) || '').trim();
    if (hostHint) {
      const byHost = devices.find(d => d && d.host_id === hostHint);
      if (byHost) return byHost;
    }
    const id = String(agentOrPeerId || '').trim();
    if (!id) return null;
    return devices.find(d => d && Array.isArray(d.members) && d.members.some(m => m && (m.peer_id === id || m.agent_id === id || m.display_name === id))) || null;
  }

  function inspFindPerson(personIdOrObj) {
    if (personIdOrObj && typeof personIdOrObj === 'object') {
      const pid = String(personIdOrObj.person_id || personIdOrObj.id || '').trim();
      const matched = pid ? (Array.isArray(state.people) ? state.people : []).find(p => p && String(p.person_id || p.id || '').trim() === pid) : null;
      return matched ? { ...matched, ...personIdOrObj } : personIdOrObj;
    }
    const pid = String(personIdOrObj || '').trim();
    if (!pid) return null;
    const hit = (Array.isArray(state.people) ? state.people : []).find(p => p && (String(p.person_id || p.id || '').trim() === pid || String(p.display_name || p.name || '').trim() === pid));
    if (hit) return hit;
    if (pid === 'owner' || pid === 'human' || pid === '대표') {
      return { person_id: 'owner', display_name: '대표', role: 'owner', status: 'active' };
    }
    return { person_id: pid, display_name: lookupPersonDisplayName(pid) || '팀원', role: 'member', status: 'active' };
  }

  function inspFindLinkedThreads({ taskId = '', prNumber = null, threadId = '', areaId = '', areaName = '' } = {}) {
    const tid = String(taskId || '').trim();
    const thrId = String(threadId || '').trim();
    const aid = String(areaId || '').trim();
    const aname = String(areaName || '').trim();
    const prStr = prNumber ? String(prNumber).trim() : '';
    const seen = new Set();
    const out = [];
    for (const th of (Array.isArray(state.threads) ? state.threads : [])) {
      if (!th || !th.thread_id || seen.has(th.thread_id)) continue;
      let match = false;
      if (thrId && th.thread_id === thrId) match = true;
      if (!match && tid) {
        if (String(th.task_id || '').trim() === tid) match = true;
        else if (parseList(th.related_tasks).some(x => String(x).trim() === tid)) match = true;
      }
      if (!match && prStr && String(th.pr_number || '').trim() === prStr) match = true;
      if (!match && (aid || aname) && !tid && !prStr && !thrId) {
        if (aid && String(th.area_id || '').trim() === aid) match = true;
        else if (aname && String(th.area_name || '').trim() === aname) match = true;
        else if (parseList(th.related_areas).some(r => (aid && r === aid) || (aname && r === aname))) match = true;
      }
      if (match) {
        seen.add(th.thread_id);
        out.push(th);
      }
    }
    return out;
  }

  function inspFindInflightByTaskId(taskId) {
    const tid = String(taskId || '').trim();
    if (!tid) return null;
    const sections = (state.inflight && Array.isArray(state.inflight.sections)) ? state.inflight.sections : [];
    for (const sec of sections) {
      for (const it of (Array.isArray(sec.items) ? sec.items : [])) {
        if (it && String(it.id || it.task_id || '').trim() === tid) return it;
      }
    }
    return null;
  }

  function inspIsTaskLate(t) {
    if (!t || isTaskProgressDoneStatus(t.status) || t.status === 'cancelled') return false;
    const due = Number(t.due_at || 0);
    return Number.isFinite(due) && due > 0 && due < Date.now();
  }

  function inspIsTaskBlocked(t) {
    const s = String((t && t.status) || '').trim().toLowerCase();
    return s === 'blocked' || s === 'failed' || s === 'rejected';
  }

  function inspTaskSortWeight(t) {
    if (!t) return 9;
    if (isTaskProgressDoneStatus(t.status)) return 5;
    if (t.status === 'cancelled') return 6;
    const blocked = inspIsTaskBlocked(t);
    const late = inspIsTaskLate(t);
    if (blocked && late) return 0;
    if (blocked) return 1;
    if (late) return 2;
    if (t.status === 'running' || t.status === 'verifying') return 3;
    return 4;
  }

  function inspSortTasksByUrgency(list) {
    return (Array.isArray(list) ? list : []).slice().sort((a, b) => {
      const wa = inspTaskSortWeight(a);
      const wb = inspTaskSortWeight(b);
      if (wa !== wb) return wa - wb;
      const da = Number(a.due_at || 0) || Number.MAX_SAFE_INTEGER;
      const db = Number(b.due_at || 0) || Number.MAX_SAFE_INTEGER;
      if (da !== db) return da - db;
      return String(a.title || '').localeCompare(String(b.title || ''), 'ko');
    });
  }

  function inspTaskStatusReason(t) {
    if (!t) return '';
    const explicit = [
      t.block_reason,
      t.meta && t.meta.block_reason,
      t.blocked_reason,
      t.status_reason,
      t.rework_reason,
      t.close_reason,
      t.quiet_reason,
      t.reason,
      t.waiting_reason
    ].map(v => String(v || '').trim()).find(Boolean);
    if (explicit) return explicit;
    if (inspIsTaskBlocked(t)) {
      const deps = parseList(t.depends_on);
      const openDeps = deps
        .map(did => (state.tasks || []).find(x => x && x.task_id === did))
        .filter(x => x && !isTaskProgressDoneStatus(x.status) && x.status !== 'cancelled');
      if (openDeps.length) {
        return `선행 할일 대기 중: ${openDeps.map(x => x.title || '선행 할일').join(', ')}`;
      }
      if (t.status === 'failed' || t.status === 'rejected') return '작업이 중단되어 다시 시작하거나 확인이 필요합니다.';
      return '막힘 사유가 아직 기록되지 않았습니다.';
    }
    if (typeof isTaskQuietOrStuck === 'function' && isTaskQuietOrStuck(t)) {
      return '최근 진행 신호가 조용합니다. 담당 컴퓨터나 에이전트를 확인하세요.';
    }
    return '';
  }

  function inspTaskAssigneeHtml(t, opts = {}) {
    if (!t) return '';
    if (isHumanAssignedTask(t)) {
      const pid = String(t.assignee_person_id || '').trim() || 'owner';
      const label = resolvePeerDisplayName(pid, t);
      const link = inspRefBtnHtml('person', pid, label, { inline: Boolean(opts.inline), title: `${label} 정보 열기` });
      return `<span class="pt-human-assignee"><span class="badge pt-human-badge">사람</span>${link || esc(label)}</span>`;
    }
    const aid = String(t.assignee_id || '').trim();
    const dev = inspFindDeviceForAgent(aid, t);
    if (!aid && !dev) return '';
    const parts = [];
    let peerNorm = '';
    if (aid) {
      const peerName = resolvePeerDisplayName(aid, t);
      peerNorm = String(peerName || '').trim().toLowerCase();
      if (peerName && !/^mcp-[a-f0-9-]+$/i.test(peerName)) {
        parts.push(`<span>${esc(peerName)}</span>`);
      }
    }
    if (dev && dev.host_id) {
      const devLabel = dev.display_name || '컴퓨터';
      const devNorm = String(devLabel || '').trim().toLowerCase();
      if (peerNorm && devNorm && peerNorm === devNorm) {
        parts.length = 0;
      }
      parts.push(inspRefBtnHtml('device', dev.host_id, devLabel, { inline: Boolean(opts.inline), title: `${devLabel} 상세 열기` }));
    }
    return parts.join('<span class="muted">·</span>');
  }

  function inspTaskRowHtml(t, opts = {}) {
    if (!t || !t.task_id) return '';
    const late = inspIsTaskLate(t);
    const metaParts = [];
    if (late) metaParts.push('<span class="badge danger">늦음</span>');
    metaParts.push(statusBadge(t.status));
    if (opts.showDue && t.due_at) metaParts.push(`<span class="muted">${esc(fmtDate(t.due_at))}</span>`);
    const ownerHtml = opts.showAssignee ? inspTaskAssigneeHtml(t, { inline: true }) : '';
    return `
      <div class="insp-ref-row">
        <div class="insp-ref-row-main">
          <button type="button" class="insp-ref-row-title" data-ref="${esc(`task:${t.task_id}`)}" title="${esc(t.title || '할일')} 열기">${esc(t.title || '이름 없는 할일')}</button>
        </div>
        <div class="insp-ref-row-meta">${metaParts.join('')}${ownerHtml ? `<span class="muted">·</span>${ownerHtml}` : ''}</div>
      </div>`;
  }

  function inspThreadStatusKo(st) {
    const map = { open: '논의 중', needs_human: '결정 필요', resolved: '결정됨', closed: '닫힘' };
    return map[String(st || '').trim()] || String(st || '').trim();
  }

  function dedupeInspHistoryEntries(entries, kind = 'timeline') {
    const seenIds = new Set();
    const seenFps = new Set();
    const out = [];
    for (const e of (Array.isArray(entries) ? entries : [])) {
      if (!e || typeof e !== 'object') continue;
      let idKey = '';
      if (kind === 'audit' || e.type === 'audit') {
        if (e.seq !== undefined && e.seq !== null) idKey = `audit-seq:${e.seq}`;
        else if (e.id !== undefined && e.id !== null) idKey = `audit-id:${e.id}`;
      } else if (e.type === 'evidence') {
        if (e.evidence_id !== undefined && e.evidence_id !== null) idKey = `ev-id:${e.evidence_id}`;
        else if (e.id !== undefined && e.id !== null) idKey = `ev-rawid:${e.id}`;
      } else if (kind === 'comment' || e.comment_id !== undefined) {
        if (e.comment_id !== undefined && e.comment_id !== null) idKey = `cmt:${e.comment_id}`;
        else if (e.id !== undefined && e.id !== null) idKey = `cmt-id:${e.id}`;
      } else if (e.id !== undefined && e.id !== null) {
        idKey = `id:${e.type || ''}:${e.id}`;
      }
      const rawAt = Number(e.reported_at ?? e.created_at ?? e.at ?? 0);
      const sec = Number.isFinite(rawAt) && rawAt > 0 ? Math.floor(rawAt / 1000) : String(e.reported_at ?? e.created_at ?? e.at ?? '');
      let fp = '';
      if (kind === 'audit' || e.type === 'audit') {
        fp = `a|${sec}|${String(e.event || '').trim()}|${String(e.actor || '').trim()}|${JSON.stringify(e.detail ?? null)}`;
      } else if (e.type === 'evidence') {
        fp = `ev|${sec}|${String(e.fork_id || '').trim()}|${String(e.decision || '').trim()}|${String(e.producer_model || e.reporter_peer_id || '').trim()}`;
      } else {
        fp = `c|${sec}|${String(e.entry_kind || e.type || '').trim()}|${String(e.author || '').trim()}|${String(e.body || '').trim()}`;
      }
      if ((idKey && seenIds.has(idKey)) || seenFps.has(fp)) continue;
      if (idKey) seenIds.add(idKey);
      seenFps.add(fp);
      out.push(e);
    }
    return out;
  }

  async function inspOpenRefLocal(kind, id) {
    const k = String(kind || '').trim().toLowerCase();
    const rawId = String(id || '').trim();
    if (!k || !rawId) return;
    if (k === 'task' || k === 'tasks') {
      const t = (state.tasks || []).find(x => x && x.task_id === rawId);
      if (t) await openTaskInspector(t);
      else toast('해당 할일을 찾을 수 없습니다.', 'err');
      return;
    }
    if (k === 'milestone' || k === 'milestones' || k === 'ms') {
      const m = inspFindAllMilestones().find(x => x && x.milestone_id === rawId);
      if (m) openMilestoneInspector(m);
      else toast('해당 목표를 찾을 수 없습니다.', 'err');
      return;
    }
    if (k === 'decision' || k === 'decisions' || k === 'thread' || k === 'threads') {
      await openThreadInspector(rawId);
      return;
    }
    if (k === 'pr' || k === 'prs' || k === 'inflight') {
      const it = inspFindInflightByTaskId(rawId);
      if (it) await openInflightInspector(it);
      else {
        const t = (state.tasks || []).find(x => x && x.task_id === rawId);
        if (t) await openTaskInspector(t);
        else toast('해당 PR을 찾을 수 없습니다.', 'err');
      }
      return;
    }
    if (k === 'device' || k === 'devices' || k === 'host') {
      const d = (state.devices || []).find(x => x && x.host_id === rawId);
      if (d) openDeviceInspector(d);
      else toast('해당 컴퓨터를 찾을 수 없습니다.', 'err');
      return;
    }
    if (k === 'person' || k === 'people' || k === 'member') {
      const p = inspFindPerson(rawId);
      if (p) openPersonInspector(p);
      else toast('해당 사람을 찾을 수 없습니다.', 'err');
      return;
    }
    if (k === 'area' || k === 'areas') {
      const a = (state.areas || []).find(x => x && (x.area_id === rawId || x.name === rawId));
      if (a) openAreaInspector(a);
      else toast('해당 영역을 찾을 수 없습니다.', 'err');
      return;
    }
    if (k === 'project' || k === 'projects') {
      const p = (state.projects || []).find(x => x && x.project_id === rawId);
      if (p && typeof openProjectInspector === 'function') openProjectInspector(p);
      else await switchTab('portfolio');
    }
  }

  function mobInspJumpChipsHtml(chips) {
    const list = (chips || []).filter(Boolean);
    if (!list.length) return '';
    return `
      <div class="mob-insp-jump-row" role="group" aria-label="관련 항목 바로가기">
        ${list.map(c => {
          const refAttr = (c.refKind && c.id)
            ? ` data-ref="${esc(`${c.refKind}:${c.id}`)}"`
            : (c.listKind
              ? ` data-list="${esc(c.listKind)}"${c.filter ? ` data-filter="${esc(c.filter)}"` : ''}`
              : ` data-insp-jump="${esc(c.tab)}" data-jump-id="${esc(c.id || '')}" data-jump-kind="${esc(c.kind || 'tab')}"`);
          return `<button type="button" class="mob-insp-jump-chip"${refAttr} title="${esc(c.title || c.label)}">${esc(c.label)} <span aria-hidden="true">↗</span></button>`;
        }).join('')}
      </div>`;
  }

  function bindInspCommonEvents() {
    const root = document.getElementById('inspBody');
    if (!root) return;
    root.querySelectorAll('[data-copy-raw-id]').forEach(btn => {
      if (btn.dataset.copyBound) return;
      btn.dataset.copyBound = '1';
      btn.addEventListener('click', async e => {
        e.preventDefault();
        e.stopPropagation();
        const raw = btn.dataset.copyRawId || '';
        if (!raw) return;
        try {
          await navigator.clipboard.writeText(raw);
          toast('번호가 복사되었습니다.', 'ok');
        } catch {
          toast(`번호: ${raw}`, 'info');
        }
      });
    });
    root.querySelectorAll('[data-ref]').forEach(btn => {
      if (btn.dataset.inspRefBound) return;
      btn.dataset.inspRefBound = '1';
      btn.addEventListener('click', e => {
        const raw = String(btn.getAttribute('data-ref') || '').trim();
        const colonIdx = raw.indexOf(':');
        if (colonIdx <= 0) return;
        const kind = raw.slice(0, colonIdx).trim();
        const id = raw.slice(colonIdx + 1).trim();
        if (!kind || !id) return;
        // PR ㄱ의 document 위임 핸들러(openRef)가 있으면 먼저 처리되고 defaultPrevented=true가 됨
        queueMicrotask(() => {
          if (e.defaultPrevented) return;
          inspOpenRefLocal(kind, id);
        });
      });
    });
  }

  function bindMobInspJumpChips() {
    bindInspCommonEvents();
    document.querySelectorAll('#inspBody [data-insp-jump]').forEach(b => {
      if (b.dataset.jumpBound) return;
      b.dataset.jumpBound = '1';
      b.addEventListener('click', async () => {
        const tab = b.dataset.inspJump;
        const id = b.dataset.jumpId || '';
        const kind = b.dataset.jumpKind || 'tab';
        if (isMobileViewport()) closeMobInspectorSheet();
        await mobNavigateWithReturn(tab, { id, kind });
      });
    });
  }

  function openPersonInspector(personOrId) {
    const p = inspFindPerson(personOrId) || { person_id: 'owner', display_name: '대표', role: 'owner' };
    const pid = String(p.person_id || p.id || 'owner').trim();
    const displayName = String(p.display_name || p.name || (pid === 'owner' ? '대표' : '팀원')).trim();
    const assigned = inspSortTasksByUrgency(
      (state.tasks || []).filter(t => isHumanAssignedTask(t) && String(t.assignee_person_id || '').trim() === pid)
    );
    const activeAssigned = assigned.filter(t => !isTaskProgressDoneStatus(t.status) && t.status !== 'cancelled');
    const devMap = new Map();
    const addDev = d => {
      if (!d || !d.host_id) return;
      const existing = (state.devices || []).find(x => x && x.host_id === d.host_id);
      const merged = existing ? { ...d, ...existing } : d;
      if (!devMap.has(d.host_id)) devMap.set(d.host_id, merged);
    };
    (Array.isArray(p.devices) ? p.devices : []).forEach(addDev);
    (Array.isArray(state.devices) ? state.devices : []).forEach(d => {
      if (!d) return;
      if (String(d.person_id || '').trim() === pid || String(d.owner_person_id || '').trim() === pid) addDev(d);
      else if (Array.isArray(d.members) && d.members.some(m => m && String(m.person_id || '').trim() === pid)) addDev(d);
    });
    const linkedDevices = Array.from(devMap.values()).filter(d => !isDeviceRevoked(d));
    const rawProjects = Array.isArray(p.projects) && p.projects.length
      ? p.projects
      : (pid === 'owner' ? (state.projects || []) : []);
    const projSeen = new Set();
    const visibleProjects = [];
    for (const pr of rawProjects) {
      const projId = String((pr && (pr.project_id || pr.id)) || '').trim();
      if (!projId || projSeen.has(projId)) continue;
      projSeen.add(projId);
      const liveProj = (state.projects || []).find(x => x && x.project_id === projId);
      visibleProjects.push(liveProj || pr);
    }
    const roleLabel = p.role === 'owner' ? '대표' : (p.role ? humanRoleLabel(p.role) : '');
    const statusCls = p.status === 'removed' ? 'danger' : 'ok';
    const statusTxt = p.status === 'removed' ? '해제됨' : '참여 중';
    setInspector('사람', displayName, `
      <div class="insp-sec mob-insp-readfirst">
        <h4>핵심 요약 ${inspIdCopyBarHtml(pid)}</h4>
        <div class="mob-rf-grid">
          ${mobReadFirstCell('상태', `<span class="badge ${statusCls}">${esc(statusTxt)}</span>`)}
          ${roleLabel ? mobReadFirstCell('역할', `<span class="badge">${esc(roleLabel)}</span>`) : ''}
          ${mobReadFirstCell('맡은 할일', `<span class="badge">${assigned.length}건 (진행 ${activeAssigned.length})</span>`)}
          ${mobReadFirstCell('연결한 컴퓨터', `<span class="badge">${linkedDevices.length}대</span>`)}
        </div>
        ${assigned.length ? `
          <div class="insp-summary-group">
            <div class="insp-summary-label">맡은 할일</div>
            <div class="insp-ref-list">${assigned.map(t => inspTaskRowHtml(t, { showDue: true })).join('')}</div>
          </div>` : ''}
        ${linkedDevices.length ? `
          <div class="insp-summary-group">
            <div class="insp-summary-label">연결한 컴퓨터</div>
            <div class="insp-ref-list">${linkedDevices.map(d => {
              const dp = devicePresenceMeta(d);
              return `<div class="insp-ref-row"><div class="insp-ref-row-main"><button type="button" class="insp-ref-row-title" data-ref="${esc(`device:${d.host_id}`)}" title="${esc(d.display_name || '컴퓨터')} 열기">${esc(d.display_name || '컴퓨터')}</button></div><div class="insp-ref-row-meta"><span class="badge ${dp.cls}">${esc(dp.lbl)}</span></div></div>`;
            }).join('')}</div>
          </div>` : ''}
        ${visibleProjects.length ? `
          <div class="insp-summary-group">
            <div class="insp-summary-label">볼 수 있는 프로젝트</div>
            <div class="insp-summary-chips">${visibleProjects.map(pr => inspRefBtnHtml('project', pr.project_id, pr.name || '프로젝트')).join('')}</div>
          </div>` : ''}
      </div>
    `, { type: 'person', id: pid, title: displayName, data: p });
    bindMobInspJumpChips();
  }

  function buildFeedItems() {
    const items = [...state.feedEvents];
    state.threads.slice(0, 6).forEach(t => {
      items.push({ at: t.updated_at || t.created_at, kind: t.kind, msg: `${t.title}` });
    });
    return items.sort((a, b) => (b.at || 0) - (a.at || 0)).slice(0, 20);
  }

  function renderFeedInspector() {
    state.inspMode = 'feed';
    state.feedFilter = state.feedFilter || 'all';
    document.querySelectorAll('#inspModeSwitch button').forEach(b => b.classList.toggle('active', b.dataset.inspMode === 'feed'));
    const allItems = buildFeedItems();
    const items = allItems.filter(it => {
      if (state.feedFilter === 'memo') return it.kind === 'memo';
      if (state.feedFilter === 'thread') return it.kind && it.kind !== 'memo' && it.kind !== 'system';
      if (state.feedFilter === 'system') return !it.kind || it.kind === 'system';
      return true;
    });
    document.getElementById('inspEyebrow').textContent = 'LIVE FEED';
    document.getElementById('inspTitle').textContent = `최근 활동 피드 (${items.length})`;
    const headActs = document.getElementById('inspHeadActs');
    if (headActs) headActs.hidden = true;
    const bodyEl = document.getElementById('inspBody');
    bodyEl.innerHTML = `
      <div style="display:flex;align-items:center;justify-content:space-between;gap:4px;flex-wrap:wrap">
        <div style="display:flex;gap:3px;flex-wrap:wrap">
          ${[['all', '전체'], ['memo', '메모'], ['thread', '논의'], ['system', '시스템']].map(([k, l]) => `<button type="button" class="room-kind-pill ${state.feedFilter === k ? 'active' : ''}" data-feed-f="${k}">${l}</button>`).join('')}
        </div>
        ${state.feedEvents.length ? '<button type="button" class="btn xs ghost" id="btnClearLocalFeed">로컬 지우기</button>' : ''}
      </div>
      ${items.length ? items.map(it => `
        <div class="insp-sec" style="padding:8px 10px">
          <div style="display:flex;justify-content:space-between;font:600 10px var(--mono);color:var(--muted)">
            <span>${esc(it.kind || 'event')}</span><span>${fmtTimeAgo(it.at)}</span>
          </div>
          <div style="font-size:11.5px">${esc(it.msg)}</div>
        </div>
      `).join('') : '<div class="muted" style="padding:12px 0;text-align:center">표시할 피드 이벤트가 없습니다.</div>'}
    `;
    bodyEl.querySelectorAll('[data-feed-f]').forEach(b => b.addEventListener('click', () => {
      state.feedFilter = b.dataset.feedF;
      renderFeedInspector();
    }));
    bodyEl.querySelector('#btnClearLocalFeed')?.addEventListener('click', () => {
      state.feedEvents = [];
      toast('로컬 피드 메모를 비웠습니다.', 'ok');
      renderFeedInspector();
      updateTopChrome();
    });
  }

  function openMilestoneInspector(m) {
    // ---- v0.2.8: 통일된 상단 요약 (진척 · 남은 할일: 늦은 것/막힌 것 먼저 + 담당) · 편집 접기 ----
    const msTasks = (state.tasks || []).filter(x => x.milestone_id === m.milestone_id);
    const hasHubMsProgress = m && (m.total_count !== undefined && m.total_count !== null);
    const { done: msDone, total: msTotal, pct: msPct } = hasHubMsProgress
      ? readHubProgress(m)
      : (() => {
          const countable = msTasks.filter(x => x.status !== 'cancelled');
          const d = countable.filter(x => isTaskProgressDoneStatus(x.status)).length;
          const tot = countable.length;
          return { done: d, total: tot, pct: tot ? Math.round((d / tot) * 100) : 0 };
        })();
    const remainingTasks = inspSortTasksByUrgency(
      msTasks.filter(x => !isTaskProgressDoneStatus(x.status) && x.status !== 'cancelled')
    );
    const lateCnt = remainingTasks.filter(inspIsTaskLate).length;
    const blockedCnt = remainingTasks.filter(inspIsTaskBlocked).length;
    const msSpecCnt = msTasks.filter(x => x.spec_path || x.spec_url).length;
    const msIssueCnt = msTasks.filter(x => x.issue_number || x.issue_url).length;
    const mh = resolveMilestoneHealth(m);
    const dcLbl = fmtMilestoneDueChangeLabel(m);
    setInspector('목표', m.title, `
      <div class="insp-sec mob-insp-readfirst">
        <h4>핵심 요약 ${inspIdCopyBarHtml(m.milestone_id)}</h4>
        <div class="mob-rf-grid">
          ${mobReadFirstCell('진척', `<span class="tabular-nums">${msTotal === 0 ? '할일 없음' : `${msDone}/${msTotal} 완료 (${msPct}%)`}</span>`)}
          ${m.health ? mobReadFirstCell('상태', milestoneHealthBadge(m)) : (m.status ? mobReadFirstCell('상태', `<span class="badge">${esc(m.status)}</span>`) : '')}
          ${m.due_at ? mobReadFirstCell('마감', esc(fmtDate(m.due_at))) : ''}
          ${remainingTasks.length ? mobReadFirstCell('남은 할일', `<span class="badge ${lateCnt || blockedCnt ? 'warn' : ''}">${remainingTasks.length}건${lateCnt ? ` · 늦음 ${lateCnt}` : ''}${blockedCnt ? ` · 막힘 ${blockedCnt}` : ''}</span>`) : ''}
        </div>
        ${mh.hasHubHealth && mh.reasons.length ? `<div class="insp-reason-note">${esc(mh.reasons.join(' · '))}</div>` : ''}
        ${dcLbl ? `<div class="ms-due-change-note">${esc(dcLbl)}</div>` : ''}
        <div class="uxi-ms-bar" role="img" aria-label="${msTotal === 0 ? '할일 없음' : `목표 완료 ${msPct}%`}"><span style="width:${msTotal === 0 ? 0 : msPct}%"></span></div>
        ${m.goal_criteria ? `<div class="uxi-ms-goal">${esc(m.goal_criteria)}</div>` : ''}
        ${(msSpecCnt || msIssueCnt) ? `<div class="uxi-ms-meta tabular-nums">설계 연결 ${msSpecCnt}건 · 이슈 연결 ${msIssueCnt}건</div>` : ''}
        ${remainingTasks.length ? `
          <div class="insp-summary-group">
            <div class="insp-summary-label">남은 할일 (늦은 것 · 막힌 것 먼저)</div>
            <div class="insp-ref-list">${remainingTasks.map(t => inspTaskRowHtml(t, { showAssignee: true, showDue: true })).join('')}</div>
          </div>` : ''}
        <div style="display:flex;gap:6px;flex-wrap:wrap;margin-top:2px">
          <button type="button" class="btn sm primary" id="btnMsAddTask">+ 이 목표에 할일 추가</button>
          ${m.status === 'cancelled'
            ? `<button type="button" class="btn sm" id="btnRestoreMsInsp">다시 살리기</button>`
            : `<button type="button" class="btn sm danger-outline" id="btnCancelMsInsp">안 하기로</button>`}
        </div>
      </div>
      <div class="insp-sec">
        <details class="mob-edit-disclosure">
          <summary class="mob-edit-summary">✎ 일정 · 목표 편집 <span class="mob-edit-chev" aria-hidden="true">▾</span></summary>
          <div class="mob-edit-body">
            <h4>일정 · 목표 정밀 편집</h4>
            <div class="field-grid">
              <div class="f-group full"><label>제목</label><input id="imTitle" value="${esc(m.title)}"></div>
              <div class="f-group"><label>시작일</label><input id="imStart" type="date" value="${fmtIsoInput(m.start_at)}"></div>
              <div class="f-group"><label>마감일</label><input id="imDue" type="date" value="${fmtIsoInput(m.due_at)}"></div>
              <div class="f-group"><label>상태</label>
                <select id="imStatus">
                  ${[['planned', '예정'], ['active', '진행 중'], ['at_risk', '늦어질 수 있음'], ['done', '완료'], ['cancelled', '취소됨']].map(([s, lbl]) => `<option value="${s}" ${m.status === s ? 'selected' : ''}>${lbl}</option>`).join('')}
                </select>
              </div>
              <div class="f-group"><label>정렬 순서</label><input id="imSort" type="number" value="${(m.sort_order !== null && m.sort_order !== undefined && m.sort_order !== '' && Number.isFinite(Number(m.sort_order))) ? Number(m.sort_order) : 0}"></div>
              <div class="f-group full"><label>완료 기준 (Goal Criteria)</label><textarea id="imCriteria" rows="3">${esc(m.goal_criteria || '')}</textarea></div>
            </div>
            <div style="display:flex;gap:6px;margin-top:4px">
              <button class="btn sm primary" id="btnSaveMsInsp" style="flex:1">저장</button>
              <button class="btn sm cyan" id="btnBcastMsInsp">에이전트에 목표 공지</button>
            </div>
          </div>
        </details>
      </div>
    `, { type: 'milestone', id: m.milestone_id, title: m.title, data: m });

    document.getElementById('btnSaveMsInsp').addEventListener('click', async () => {
      try {
        const rawSort = document.getElementById('imSort').value;
        const parsedSort = (rawSort !== '' && Number.isFinite(Number(rawSort))) ? Math.trunc(Number(rawSort)) : 0;
        const r = await api(`/api/milestones/${encodeURIComponent(m.milestone_id)}`, {
          method: 'PATCH',
          body: JSON.stringify({
            title: document.getElementById('imTitle').value.trim(),
            start_at: parseIsoDateMs(document.getElementById('imStart').value, false),
            due_at: parseIsoDateMs(document.getElementById('imDue').value, true),
            status: document.getElementById('imStatus').value,
            sort_order: parsedSort,
            goal_criteria: document.getElementById('imCriteria').value.trim()
          })
        });
        toast('목표가 저장되었습니다.', 'ok', undoToastAction(r?._undoEntryId));
        await refreshAll();
      } catch (err) { toast(err.message, 'err'); }
    });
    document.getElementById('btnBcastMsInsp').addEventListener('click', () => broadcastMilestone(m.milestone_id));
    document.getElementById('btnCancelMsInsp')?.addEventListener('click', () => {
      if (typeof openCancelMilestoneModal === 'function') {
        openCancelMilestoneModal(m, {
          onDone: () => {
            const fresh = inspFindAllMilestones().find(x => x && x.milestone_id === m.milestone_id);
            if (fresh) openMilestoneInspector(fresh);
          }
        });
      }
    });
    document.getElementById('btnRestoreMsInsp')?.addEventListener('click', async () => {
      try {
        await api(`/api/milestones/${encodeURIComponent(m.milestone_id)}`, {
          method: 'PATCH',
          body: JSON.stringify({ status: 'active' })
        });
        toast('목표를 다시 살렸어요.', 'ok');
        await refreshAll();
        const fresh = inspFindAllMilestones().find(x => x && x.milestone_id === m.milestone_id);
        if (fresh) openMilestoneInspector(fresh);
      } catch (err) { toast(err.message || '다시 살리지 못했어요.', 'err'); }
    });
    document.getElementById('btnMsAddTask')?.addEventListener('click', () => {
      openAddTaskModal(null);
      const sel = document.getElementById('mtMs');
      if (sel) sel.value = m.milestone_id;
    });
  }

  // [8-03] 어디서 막힘을 풀든 공유하는 "답하고 풀기" 모달
  function openUnblockModal(task, opts = {}) {
    const rawId = String((task && task.task_id) || (typeof task === 'string' ? task : '') || '').trim();
    if (!rawId) {
      toast('막힌 할일을 찾을 수 없어요.', 'err');
      return;
    }
    const tk = (state.tasks || []).find(x => x && x.task_id === rawId)
      || (typeof task === 'object' && task ? task : { task_id: rawId });
    const title = String(tk.title || '막힌 할일').trim();
    const reasonText = (typeof inspTaskStatusReason === 'function' ? inspTaskStatusReason(tk) : '')
      || String(tk.block_reason || tk.blocked_reason || '').trim()
      || '막힌 까닭이 아직 적혀 있지 않아요.';
    const nextSt = opts.targetStatus
      || (typeof taskContinueTarget === 'function' ? taskContinueTarget(tk.status) : null)
      || 'queued';
    const idemKey = (typeof makeIdempotencyKey === 'function') ? makeIdempotencyKey() : `unb-${Date.now()}`;
    const bodyHtml = `
      <div style="display:flex;flex-direction:column;gap:10px">
        <div style="font-size:13px"><b>${esc(title)}</b></div>
        <div class="insp-reason-note is-danger" role="note" style="margin:0">${esc(reasonText)}</div>
        <div class="f-group full">
          <label class="f-label" for="unblockAnswerInp">답변 또는 풀어 주는 이유</label>
          <input id="unblockAnswerInp" class="f-input" type="text" maxlength="500" placeholder="질문에 대한 답을 한 줄 적어 주세요" autocomplete="off" aria-describedby="unblockSecretWarn unblockErr">
          <div id="unblockSecretWarn" class="muted" style="font-size:11.5px;margin-top:4px">비밀번호나 토큰은 적지 마세요</div>
        </div>
        <div id="unblockErr" class="pt-inline-err" role="alert" hidden></div>
      </div>
    `;
    let busy = false;
    const runUnblock = async (withAnswer) => {
      if (busy) return;
      const inp = document.getElementById('unblockAnswerInp');
      const errEl = document.getElementById('unblockErr');
      const retryBtn = document.getElementById('btnUnblockRetryOnly');
      const submitBtn = document.getElementById('btnSubmitModal');
      const answer = String((inp && inp.value) || '').trim();
      if (errEl) { errEl.textContent = ''; errEl.hidden = true; }
      if (inp) inp.removeAttribute('aria-invalid');
      if (withAnswer && !answer) {
        if (inp) inp.setAttribute('aria-invalid', 'true');
        if (errEl) {
          errEl.textContent = "답을 한 줄 적어 주세요. 답 없이 진행하려면 '그냥 다시 해 보기'를 눌러 주세요.";
          errEl.hidden = false;
        }
        inp?.focus();
        return;
      }
      busy = true;
      if (retryBtn) retryBtn.disabled = true;
      if (submitBtn) submitBtn.disabled = true;
      try {
        if (withAnswer && answer) {
          await api(`/api/tasks/${encodeURIComponent(rawId)}/comments`, {
            method: 'POST',
            headers: (typeof idempotencyHeaders === 'function') ? idempotencyHeaders(`${idemKey}-cmt`) : undefined,
            body: JSON.stringify({ author: 'human', body: answer, entry_kind: 'comment' }),
          });
        }
        const r = await api(`/api/tasks/${encodeURIComponent(rawId)}/transition`, {
          method: 'POST',
          headers: (typeof idempotencyHeaders === 'function') ? idempotencyHeaders(idemKey) : undefined,
          body: JSON.stringify({ status: nextSt, actor: 'human' }),
        });
        const localTask = (state.tasks || []).find(x => x && x.task_id === rawId);
        if (localTask) localTask.block_reason = null;
        closeModal(true);
        const waitingCnt = (state.tasks || []).filter(x => x && x.task_id !== rawId && parseList(x.depends_on).includes(rawId)).length;
        const unblockMsg = waitingCnt > 0
          ? `막힘을 풀었어요 · 기다리던 할일 ${waitingCnt}개가 움직여요`
          : (withAnswer ? `막힘을 풀었어요 · '${truncText(title, 20)}' 답을 남겼어요` : `막힘을 풀었어요 · '${truncText(title, 20)}' 다시 해 보기로 옮겼어요`);
        toast(unblockMsg, 'ok', undoToastAction(r?._undoEntryId));
        await refreshAll();
        if (typeof opts.onDone === 'function') await opts.onDone(r);
      } catch (err) {
        const msg = String((err && err.message) || '막힘을 풀지 못했어요.');
        if (errEl) { errEl.textContent = msg; errEl.hidden = false; }
        toast(msg, 'err');
      } finally {
        busy = false;
        if (retryBtn && retryBtn.isConnected) retryBtn.disabled = false;
        if (submitBtn && submitBtn.isConnected) submitBtn.disabled = false;
      }
    };

    openModal('막힘 풀기', bodyHtml, async () => {
      await runUnblock(true);
    }, false, null, { submitBusyLabel: '푸는 중…' });

    const submitBtn = document.getElementById('btnSubmitModal');
    if (submitBtn) submitBtn.textContent = '답하고 풀기';
    const foot = document.getElementById('modalFoot');
    const oldRetry = foot ? foot.querySelector('#btnUnblockRetryOnly') : null;
    if (oldRetry) oldRetry.remove();
    let retryBtn = null;
    if (foot) {
      retryBtn = document.createElement('button');
      retryBtn.type = 'button';
      retryBtn.id = 'btnUnblockRetryOnly';
      retryBtn.className = 'btn sm';
      retryBtn.style.marginRight = 'auto';
      retryBtn.textContent = '그냥 다시 해 보기';
      retryBtn.addEventListener('click', () => { runUnblock(false); });
      foot.prepend(retryBtn);
    }
    state._modalCleanup = () => {
      const f = document.getElementById('modalFoot');
      const rb = f ? f.querySelector('#btnUnblockRetryOnly') : null;
      if (rb) rb.remove();
    };
    const inp = document.getElementById('unblockAnswerInp');
    inp?.addEventListener('keydown', ev => {
      const ime = (typeof isImeComposing === 'function') ? isImeComposing(ev) : Boolean(ev && (ev.isComposing || ev.keyCode === 229 || ev.which === 229));
      if (ime) return;
      if (ev.key === 'Enter') {
        ev.preventDefault();
        runUnblock(true);
      }
    });
    inp?.addEventListener('input', () => {
      inp.removeAttribute('aria-invalid');
      const errEl = document.getElementById('unblockErr');
      if (errEl) { errEl.textContent = ''; errEl.hidden = true; }
    });
    requestAnimationFrame(() => { try { inp?.focus(); } catch {} });
  }
  if (typeof window !== 'undefined') window.openUnblockModal = openUnblockModal;

  async function openTaskInspector(t, opts = {}) {
    const turnStatus = wsTaskStatus(t);
    const hasActualFailure = turnStatus === 'failed'
      || turnStatus === 'rejected'
      || Number(t.attempt || 0) > 1
      || Number(t.retries || 0) > 0
      || Number(t.retry_count || 0) > 0
      || Boolean(t.last_error || t.failed_at);
    const turnRetryable = WS_RETRYABLE_TASK_STATUSES.has(turnStatus) && hasActualFailure;
    const turnContinueTarget = turnRetryable ? taskContinueTarget(t.status) : null;
    const turnIsFail = turnStatus === 'failed' || turnStatus === 'rejected';
    // ---- v0.2.8: 통일된 상단 요약 (데스크톱·모바일 공통) + 양방향 의존성 + 빈 논의 버튼 숨김 ----
    const rfArea = (state.areas || []).find(x => x.area_id === t.area_id || (t.area_name && x.name === t.area_name));
    const rfMilestone = inspFindAllMilestones().find(x => x.milestone_id === t.milestone_id);
    const rfThreads = inspFindLinkedThreads({ taskId: t.task_id, prNumber: t.pr_number });
    const rfThread = rfThreads[0] || null;
    const rfDeps = parseList(t.depends_on);
    const rfDepTasks = rfDeps.map(did => ({ id: did, task: (state.tasks || []).find(x => x && x.task_id === did) }));
    const rfWaitingTasks = inspSortTasksByUrgency(
      (state.tasks || []).filter(x => x && x.task_id !== t.task_id && parseList(x.depends_on).includes(t.task_id))
    );
    const rfReason = inspTaskStatusReason(t);
    const rfLate = inspIsTaskLate(t);
    const rfAssigneeHtml = inspTaskAssigneeHtml(t, { inline: true });
    const rfBranch = displayTaskBranch(t);
    const rfPrItem = t.pr_number ? inspFindInflightByTaskId(t.task_id) : null;
    const rfPrioCls = t.priority === 'P0' ? 'danger' : (t.priority === 'P1' ? 'warn' : '');
    const inspIsCancelled = t.status === 'cancelled';
    const isUnapprovedProposal = !inspIsCancelled && (
      t.pending_approval === true
      || String(t.proposal_status || '').trim().toLowerCase() === 'pending'
      || (String(t.proposed_by_person_id || '').trim() !== '' && !(t.approved_at !== null && t.approved_at !== undefined && t.approved_at !== '' && Number.isFinite(Number(t.approved_at))))
    );
    const isBlockedTask = inspIsTaskBlocked(t) && !isUnapprovedProposal && !inspIsCancelled;
    const isNoProgressTask = Boolean(t.no_progress === true) && !isBlockedTask && !isUnapprovedProposal && !inspIsCancelled && !isTaskProgressDoneStatus(t.status);
    const isSilentStuckTask = Boolean(
      !isBlockedTask && !isUnapprovedProposal && !inspIsCancelled && !isTaskProgressDoneStatus(t.status)
      && (t.device_silent === true || t.maybe_stuck === true || (typeof isTaskQuietOrStuck === 'function' && isTaskQuietOrStuck(t)))
    );
    const rawProposerName = String(t.proposed_by_name || t.proposer_name || '').trim();
    const proposerName = rawProposerName && !/^PER-/i.test(rawProposerName)
      ? rawProposerName
      : resolveHandoffPersonName(t.proposed_by_person_id);
    const openedFromList = ['portfolio', 'threads'].includes(opts.fromTab || state.tab);
    const dueCellHtml = (!isUnapprovedProposal && !inspIsCancelled)
      ? `<button type="button" class="cir-inline-pick tabular-nums" data-insp-due-pop="${esc(t.task_id)}" aria-haspopup="dialog" title="눌러서 마감 날짜 바꾸기">${esc(t.due_at ? fmtDate(t.due_at) : '마감 없음')}</button>`
      : (t.due_at ? esc(fmtDate(t.due_at)) : '');
    const waitImpactSuffix = rfWaitingTasks.length > 0 ? ` · 할일 ${rfWaitingTasks.length}개가 기다려요` : '';
    const summaryCardHtml = isBlockedTask
      ? `<div id="inspTopSummaryCard" style="border:1px solid var(--red-bd, var(--border));background:var(--red-bg, var(--surface));border-radius:10px;padding:12px;display:flex;flex-direction:column;gap:8px">
          <div style="font-size:13px;font-weight:700;color:var(--text);line-height:1.45" role="status">막힘 · ${esc(rfReason || '막힌 까닭이 아직 기록되지 않았어요')}${esc(waitImpactSuffix)}</div>
          <div style="display:flex;gap:6px;align-items:center">
            <input type="text" id="inspTopUnblockInp" class="f-input" maxlength="500" placeholder="답변을 한 줄 적어 주세요" aria-label="막힘 풀기 답변" autocomplete="off" style="flex:1;min-width:0;min-height:38px">
            <button type="button" class="btn sm primary" id="btnTopUnblockSubmit" style="min-height:38px;white-space:nowrap">풀어 주기</button>
          </div>
          <div class="muted" style="font-size:11px">비밀번호나 토큰은 적지 마세요</div>
          <div id="inspTopUnblockErr" class="pt-inline-err" role="alert" hidden></div>
        </div>`
      : isUnapprovedProposal
        ? `<div id="inspProposalBanner" style="border:1px solid var(--cyan-bd, var(--border));background:var(--cyan-bg, var(--surface));border-radius:10px;padding:12px;display:flex;flex-direction:column;gap:8px">
            <div style="font-size:13px;font-weight:700;color:var(--text);line-height:1.45" role="note">${esc(proposerName)}님의 제안이에요 — 받기 전에는 실행할 수 없어요.</div>
            <div style="display:flex;gap:6px;flex-wrap:wrap">
              <button type="button" class="btn sm primary" id="btnInspProposalApprove">받기</button>
              <button type="button" class="btn sm danger-outline" id="btnInspProposalRejectToggle">안 할래요</button>
            </div>
            <div id="inspProposalRejectBox" hidden>
              <div style="display:flex;gap:6px;flex-wrap:wrap;align-items:center">
                <input type="text" id="inspProposalRejectInput" class="f-input" maxlength="300" placeholder="안 할래요 이유를 적어 주세요 (선택)" aria-label="안 할래요 이유 (선택)" style="flex:1;min-width:160px">
                <button type="button" class="btn sm danger" id="btnInspProposalRejectSubmit">안 할래요 확정</button>
              </div>
            </div>
            <div id="inspProposalErr" class="pt-inline-err" role="alert" hidden></div>
          </div>`
        : inspIsCancelled
          ? `<div id="inspTopSummaryCard" style="border:1px solid var(--border);background:var(--surface);border-radius:10px;padding:12px;display:flex;align-items:center;justify-content:space-between;gap:8px;flex-wrap:wrap">
              <div style="font-size:13px;font-weight:600;color:var(--soft)">취소됨${t.close_reason ? ` · ${esc(t.close_reason)}` : ''}</div>
              <button type="button" class="btn sm" id="btnRestoreTaskInsp">다시 살리기</button>
            </div>`
          : (isNoProgressTask || isSilentStuckTask)
            ? `<div id="inspTopSummaryCard" style="border:1px solid var(--amber-bd, var(--border));background:var(--amber-bg, var(--surface));border-radius:10px;padding:12px;display:flex;flex-direction:column;gap:8px">
                <div style="font-size:13px;font-weight:700;color:var(--text);line-height:1.45">${isNoProgressTask ? '소식 없음' : '신호 없음'} · ${esc(rfReason || (isNoProgressTask ? '오래 진행 소식이 없어요' : '담당 컴퓨터 신호가 끊겼어요'))}${esc(waitImpactSuffix)}</div>
                <div><button type="button" class="btn sm primary" id="btnTopReassignJump">다시 맡기기</button></div>
              </div>`
            : `<div id="inspTopSummaryCard" style="border:1px solid var(--border);background:var(--surface);border-radius:10px;padding:12px;display:flex;flex-direction:column;gap:6px">
                <div style="display:flex;align-items:center;justify-content:space-between;gap:8px;flex-wrap:wrap">
                  <div style="display:flex;align-items:center;gap:6px;flex-wrap:wrap">${statusBadge(t.status)}${rfLate ? '<span class="badge danger">늦음</span>' : ''}${rfWaitingTasks.length > 0 ? `<span style="font-size:12px;color:var(--soft)">할일 ${rfWaitingTasks.length}개가 기다려요</span>` : ''}</div>
                  ${openedFromList ? `<button type="button" class="btn xs ghost" id="btnInspViewInTasks">할일 화면에서 보기 ↗</button>` : ''}
                </div>
                ${rfReason ? `<div style="font-size:12.5px;color:var(--soft);line-height:1.45">${esc(rfReason)}</div>` : ''}
              </div>`;
    const rfSummaryHtml = `
      ${summaryCardHtml}
      <div class="insp-kv-list" style="margin-top:8px">
        ${openedFromList && (isBlockedTask || isUnapprovedProposal || inspIsCancelled || isNoProgressTask || isSilentStuckTask) ? inspKvRowHtml('화면', `<button type="button" class="btn xs ghost" id="btnInspViewInTasks">할일 화면에서 보기 ↗</button>`) : ''}
        ${rfAssigneeHtml ? inspKvRowHtml('담당', rfAssigneeHtml) : ''}
        ${rfMilestone ? inspKvRowHtml('목표', inspRefBtnHtml('milestone', rfMilestone.milestone_id, rfMilestone.title, { inline: true })) : ''}
        ${dueCellHtml ? inspKvRowHtml('마감', dueCellHtml) : (t.start_at ? inspKvRowHtml('일정', esc(fmtDateRange(t.start_at, t.due_at))) : '')}
        ${rfArea ? inspKvRowHtml('영역', inspRefBtnHtml('area', rfArea.area_id, rfArea.name, { inline: true })) : ''}
        ${t.priority ? inspKvRowHtml('우선순위', `<span class="badge ${rfPrioCls}">${esc(t.priority)}</span>`) : ''}
        ${t.pr_number ? inspKvRowHtml('PR', inspRefBtnHtml('pr', rfPrItem ? rfPrItem.id : t.task_id, `PR #${t.pr_number}`, { inline: true })) : ''}
        ${rfBranch ? inspKvRowHtml('브랜치', `<span class="mono">${esc(rfBranch)}</span>`) : ''}
      </div>
      ${!isUnapprovedProposal && !isTaskProgressDoneStatus(t.status) && t.status !== 'cancelled' ? `
        <div class="insp-summary-group" id="taskReassignBox" style="padding:10px 0;border-bottom:1px solid var(--border)">
          <div class="insp-summary-label" style="margin-bottom:6px">다시 맡기기</div>
          <div style="display:flex;gap:6px;flex-wrap:wrap;align-items:center">
            <select id="taskReassignSel" aria-label="새 담당자 선택" style="flex:1;min-width:160px;min-height:38px">${buildReassignTargetOptionsHtml(t.project_id || state.projectId, getTaskAssigneeValue(t), { preserveCurrent: true, blankLabel: '아무나 (담당 비우기)' })}</select>
            <button type="button" class="btn sm primary" id="btnTaskReassign" style="min-height:38px">넘기기</button>
          </div>
          <div id="taskReassignFeedback" class="pt-inline-err" role="status" aria-live="polite" hidden></div>
        </div>` : ''}
      ${rfDepTasks.length ? `
        <div class="insp-summary-group" style="padding:10px 0;border-bottom:1px solid var(--border)">
          <div class="insp-summary-label">먼저 끝나야 할 일 (${rfDepTasks.length})</div>
          <div class="insp-ref-list">${rfDepTasks.map(({ id, task: dt }) => dt ? inspTaskRowHtml(dt) : `<div class="insp-ref-row"><div class="insp-ref-row-main"><button type="button" class="insp-ref-row-title" data-ref="${esc(`task:${id}`)}">선행 할일</button></div><div class="insp-ref-row-meta"><span class="muted">목록 밖</span></div></div>`).join('')}</div>
        </div>` : ''}
      ${rfWaitingTasks.length ? `
        <div class="insp-summary-group" style="padding:10px 0;border-bottom:1px solid var(--border)">
          <div class="insp-summary-label">기다리는 할일 (${rfWaitingTasks.length})</div>
          <div class="insp-ref-list">${rfWaitingTasks.map(wt => inspTaskRowHtml(wt, { showAssignee: true })).join('')}</div>
        </div>` : ''}
      ${rfThreads.length ? `
        <div class="insp-summary-group" style="padding:10px 0;border-bottom:1px solid var(--border)">
          <div class="insp-summary-label">결정 (${rfThreads.length})</div>
          <div class="insp-ref-list">${rfThreads.map(th => `<div class="insp-ref-row"><div class="insp-ref-row-main"><button type="button" class="insp-ref-row-title" data-ref="${esc(`decision:${th.thread_id}`)}" title="${esc(th.title)} 열기">${esc(th.title)}</button></div><div class="insp-ref-row-meta"><span class="badge ${th.status === 'needs_human' ? 'warn' : (th.status === 'resolved' ? 'ok' : '')}">${esc(inspThreadStatusKo(th.status))}</span></div></div>`).join('')}</div>
        </div>` : ''}
      <div id="taskTransitionInlineErr" class="pt-inline-err" role="alert" hidden></div>
    `;
    const turnRetryBannerHtml = turnRetryable ? `
      <div class="turn-retry-banner ${turnIsFail ? 'trb-fail' : ''}" role="alert">
        <span class="trb-ico" aria-hidden="true">↻</span>
        <div class="trb-body">
          <div class="trb-title">실패 턴 복구 — 이 할일은 중단되었습니다</div>
          <div class="trb-detail">상태 <code>${esc(taskStatusKo(t.status))}</code> · 마지막 체크포인트부터 이어서 진행하거나, 담당 에이전트에게 다시 보낼 수 있습니다.</div>
        </div>
        <div class="trb-acts">
          ${turnContinueTarget ? `<button type="button" class="btn sm primary" id="btnTaskTurnContinue" title="${esc(t.title)} → ${esc(taskStatusKo(turnContinueTarget))} 전이 후 담당 에이전트 재전송">이어하기</button>` : ''}
          <button type="button" class="btn sm trb-resend" id="btnTaskTurnResend" title="담당 에이전트에게 할일 재전송">재전송</button>
        </div>
      </div>` : '';

    // ---- UXI-R03 (#55): 상세 설명 · 관련 설계/이슈 · 완료 기준 체크리스트 (Read-First 영역) ----
    const uxiDescTxt = String(t.description || '').trim();
    const projRepo = ((state.projects || []).find(p => p.project_id === t.project_id) || {}).repo || '';
    const uxiSpecLabel = t.spec_url || t.spec_path || '';
    const uxiIssueUrl = t.issue_url || (t.issue_number && projRepo ? `https://github.com/${projRepo}/issues/${t.issue_number}` : '');
    const uxiSpecSafeUrl = safeHttpUrl(t.spec_url);
    const uxiIssueSafeUrl = safeHttpUrl(uxiIssueUrl);
    const uxiAcItems = Array.isArray(t.acceptance_criteria) ? t.acceptance_criteria.filter(i => i && i.text) : [];
    const uxiAcDone = uxiAcItems.filter(i => i.done).length;
    const uxiChecklistRowsHtml = () => uxiAcItems.map((item, i) => `
      <label class="uxi-check-row ${item.done ? 'is-done' : ''}">
        <input type="checkbox" data-uxi-ac-idx="${i}" ${item.done ? 'checked' : ''} aria-label="${esc(item.text)}">
        <span>${esc(item.text)}</span>
      </label>`).join('');
    const uxiDetailHtml = `
      <div class="insp-sec">
        <h4>작업 상세 설명</h4>
        <div class="uxi-task-desc">
          <div class="uxi-task-desc-txt ${uxiDescTxt ? '' : 'uxi-empty'}">${uxiDescTxt ? esc(uxiDescTxt) : '상세 설명이 아직 등록되지 않았습니다.'}</div>
          <button type="button" class="btn xs ghost uxi-desc-edit-btn" id="btnUxiDescEdit" title="상세·설계·이슈 편집 폼 열기">✎ 상세·설계·이슈 편집</button>
        </div>
      </div>
      <div class="insp-sec">
        <h4>관련 설계 · 이슈</h4>
        <div class="uxi-doc-links">
          ${(() => {
            if (!uxiSpecLabel) return '';
            const shortSpec = uxiSpecLabel.replace(/^https?:\/\/(?:www\.)?/, '').split('/').filter(Boolean).slice(-2).join('/') || uxiSpecLabel;
            return t.spec_url
              ? (uxiSpecSafeUrl
                ? `<a class="uxi-doc-chip" data-uxi-spec href="${esc(uxiSpecSafeUrl)}" target="_blank" rel="noopener noreferrer" title="${esc(uxiSpecLabel)} 열기">설계: ${esc(truncText(shortSpec, 26))} ↗</a>`
                : `<span class="uxi-doc-chip" data-uxi-spec title="안전하지 않은 설계 링크는 비활성화됨">설계: ${esc(truncText(shortSpec, 26))}</span>`)
              : `<button type="button" class="uxi-doc-chip" data-uxi-spec data-copy-text="${esc(uxiSpecLabel)}" title="클릭하여 설계 경로 복사 (${esc(uxiSpecLabel)})">설계: ${esc(truncText(shortSpec, 26))}</button>`;
          })()}
          ${t.issue_number ? (uxiIssueUrl
            ? (uxiIssueSafeUrl
              ? `<a class="uxi-doc-chip" data-uxi-issue href="${esc(uxiIssueSafeUrl)}" target="_blank" rel="noopener noreferrer" title="이슈 #${esc(t.issue_number)} 열기">${f4Icon('target', 12)} 이슈 #${esc(t.issue_number)}</a>`
              : `<span class="uxi-doc-chip" data-uxi-issue title="안전하지 않은 이슈 링크는 비활성화됨">${f4Icon('target', 12)} 이슈 #${esc(t.issue_number)}</span>`)
            : `<button type="button" class="uxi-doc-chip" data-uxi-issue data-copy-text="${esc(String(t.issue_number))}" title="클릭하여 이슈 번호 복사">${f4Icon('target', 12)} 이슈 #${esc(t.issue_number)}</button>`) : ''}
          <button type="button" class="btn xs ghost uxi-doc-add-btn" id="btnUxiDocLink" title="설계·이슈 연결 편집">${(uxiSpecLabel || t.issue_number) ? '✎ 연결 편집' : '+ 설계·이슈 연결'}</button>
        </div>
      </div>
      <div class="insp-sec">
        <h4>완료 기준 체크리스트 <span class="badge uxi-ac-cnt" id="uxiAcCnt">${uxiAcDone}/${uxiAcItems.length}</span></h4>
        <div class="uxi-checklist" id="uxiChecklist">
          <div id="uxiChecklistRows">${uxiAcItems.length ? uxiChecklistRowsHtml() : '<div class="muted" style="font-size:12px">등록된 완료 기준이 없습니다. 아래에서 추가하세요.</div>'}</div>
          <div class="uxi-check-add">
            <input type="text" id="uxiAcNewInp" placeholder="+ 완료 기준 추가 (예: 유닛테스트 통과)" autocomplete="off">
            <button type="button" class="btn sm primary" id="btnUxiAcAdd">추가</button>
          </div>
          <div id="uxiAcInlineErr" role="alert" style="color:var(--red);font-size:11.5px;margin-top:4px" hidden></div>
        </div>
      </div>
    `;

    // ---- [8-09]: 단일 통합 흐름(메모·코멘트·막힘·결정·상태이력·연결된 논의) + 단일 입력창 ----
    const uxiWorklogHtml = `
      <div class="insp-sec uxi-unified-stream" id="taskUnifiedStream">
        <h4>대화 · 기록</h4>
        <div class="uxi-tl-filters" role="group" aria-label="기록 필터">
          <button type="button" class="uxi-tl-filter active" data-tl-filter="all">전체</button>
          <button type="button" class="uxi-tl-filter" data-tl-filter="entries">대화·메모</button>
          <button type="button" class="uxi-tl-filter" data-tl-filter="audit">상태 변경</button>
          <button type="button" class="uxi-tl-filter" data-tl-filter="evidence">검증</button>
        </div>
        <div id="taskUnifiedTimeline" class="uxi-timeline">
          <div class="uxi-tl-loading" aria-busy="true" aria-label="기록 불러오는 중" style="display:flex;flex-direction:column;gap:6px"><div class="w4-skel-line" style="height:14px;width:72%"></div><div class="w4-skel-line" style="height:12px;width:92%"></div><div class="w4-skel-line" style="height:12px;width:58%"></div></div>
        </div>
        <form id="taskWorklogForm" class="uxi-wl-form uxi-unified-composer" autocomplete="off">
          <div class="uxi-unified-composer-row">
            <input type="text" name="body" class="f-input" placeholder="이 할일에 한마디 남기기" aria-label="이 할일에 한마디 남기기" autocomplete="off">
            <button type="submit" class="btn sm primary uxi-wl-submit">남기기</button>
          </div>
          <div class="uxi-unified-composer-meta">
            <div class="uxi-wl-kinds" role="group" aria-label="기록 종류 선택">
              ${[['comment', '코멘트'], ['worklog', '작업 이력'], ['blocker', '차단 사유'], ['decision', '결정 메모']].map(([k, lbl]) => `<button type="button" class="uxi-wl-kind ${k === 'comment' ? 'active' : ''}" data-wl-kind="${k}" aria-pressed="${k === 'comment' ? 'true' : 'false'}">${lbl}</button>`).join('')}
            </div>
            <input type="text" name="evidence_ref" class="uxi-wl-ref" placeholder="참조 링크 (선택)" aria-label="참조 링크 (선택)" autocomplete="off">
          </div>
          <input type="hidden" name="entry_kind" value="comment">
        </form>
      </div>
    `;
    // [2-03]: Manual 5-status buttons moved inside ⋯ menu; body stays clean
    const inspAllMilestones = inspFindAllMilestones();
    const inspStatusActionsHtml = '';
    setInspector('할일', t.title, `${turnRetryBannerHtml}
      ${rfSummaryHtml}
      ${inspStatusActionsHtml}
      ${uxiDetailHtml}
      <div class="insp-sec" style="border:0;border-top:1px solid var(--border);border-radius:0;background:transparent;padding:10px 0">
        <details class="mob-edit-disclosure">
          <summary class="mob-edit-summary">✎ 일정 · 속성 편집 <span class="mob-edit-chev" aria-hidden="true">▾</span></summary>
          <div class="mob-edit-body">
            <h4>WBS · 일정 · 의존성 편집</h4>
            <div class="field-grid">
              <div class="f-group full"><label>할일 제목</label><input id="itTitle" value="${esc(t.title)}"></div>
              <div class="f-group"><label>시작일</label><input id="itStart" type="date" value="${fmtIsoInput(t.start_at)}"></div>
              <div class="f-group"><label>마감일</label><input id="itDue" type="date" value="${fmtIsoInput(t.due_at)}"></div>
              <div class="f-group"><label>선행 의존 (쉼표 구분)</label><input id="itDeps" value="${esc(parseList(t.depends_on).join(', '))}" placeholder="먼저 끝날 할일 번호"><div id="itDepsErr" role="alert" style="color:var(--red);font-size:11px;margin-top:2px" hidden></div></div>
              <div class="f-group"><label>상위 할일 번호</label><input id="itParent" value="${esc(t.parent_task_id || '')}" placeholder="상위 할일 번호"></div>
              <div class="f-group"><label for="itAssignee">담당자</label><select id="itAssignee">${buildAssigneeSelectOptionsHtml(t.project_id || state.projectId, getTaskAssigneeValue(t), { unassignedLabel: '담당 없음' })}</select></div>
              <div class="f-group"><label for="itMilestone">목표</label>
                <select id="itMilestone">
                  <option value="" ${!t.milestone_id ? 'selected' : ''}>목표 없음</option>
                  ${inspAllMilestones.map(ms => `<option value="${esc(ms.milestone_id)}" ${String(t.milestone_id || '') === String(ms.milestone_id) ? 'selected' : ''}>${esc(ms.title || '목표')}</option>`).join('')}
                </select>
              </div>
              <div class="f-group"><label>우선순위</label>
                <select id="itPrio">${['P0', 'P1', 'P2'].map(p => `<option value="${p}" ${t.priority === p ? 'selected' : ''}>${p}</option>`).join('')}</select>
              </div>
              <div class="f-group full"><label>상세 설명</label><textarea id="itDesc" rows="3" placeholder="무엇을·왜·어떻게 할지 한 단락으로...">${esc(t.description || '')}</textarea></div>
              <div class="f-group"><label>설계 문서 경로</label><input id="itSpecPath" value="${esc(t.spec_path || '')}" placeholder="docs/specs/..."></div>
              <div class="f-group"><label>설계 문서 URL</label><input id="itSpecUrl" value="${esc(t.spec_url || '')}" placeholder="https://github.com/..."></div>
              <div class="f-group"><label>GitHub 이슈 번호</label><input id="itIssueNum" type="number" inputmode="numeric" value="${esc(t.issue_number ?? '')}" placeholder="예: 101"></div>
              <div class="f-group"><label>GitHub 이슈 URL</label><input id="itIssueUrl" value="${esc(t.issue_url || '')}" placeholder="https://github.com/.../issues/..."></div>
            </div>
            <div style="display:flex;gap:6px;margin-top:4px">
              <button class="btn sm primary" id="btnSaveTaskInsp" style="flex:1">저장</button>
              ${!isUnapprovedProposal && !inspIsCancelled ? `<button class="btn sm ${isBlockedTask ? '' : 'emerald'}" id="btnDoneTaskInsp">${isBlockedTask ? '그래도 완료 처리' : '완료 처리'}</button>` : ''}
            </div>
            <div id="taskSaveInlineErr" role="alert" style="color:var(--red);font-size:11.5px;margin-top:4px" ${opts && opts.notice ? '' : 'hidden'}>${opts && opts.notice ? esc(opts.notice) : ''}</div>
          </div>
        </details>
      </div>
      ${uxiWorklogHtml}
      <div class="insp-sec">
        <details class="mob-edit-disclosure">
          <summary class="mob-edit-summary">원본 감사 로그 <span class="mob-edit-chev" aria-hidden="true">▾</span></summary>
          <div class="mob-edit-body">
            <div id="taskAuditMoreSlot"></div>
            <div class="term-box" id="taskAuditBox" aria-busy="true"><div class="w4-skel-line" style="height:12px;width:68%;margin-bottom:5px"></div><div class="w4-skel-line" style="height:12px;width:85%"></div></div>
          </div>
        </details>
      </div>
    `, { type: 'task', id: t.task_id, title: t.title, data: t });
    bindMobInspJumpChips();

    // Shared inline unblock handler for top summary card & sticky footer ([1-07] + [2-03] + [8-07])
    const submitInlineUnblock = async answerRaw => {
      const answer = String(answerRaw || '').trim();
      const nextSt = (typeof taskContinueTarget === 'function' ? taskContinueTarget(t.status) : null) || 'queued';
      if (answer) {
        await api(`/api/tasks/${encodeURIComponent(t.task_id)}/comments`, {
          method: 'POST',
          body: JSON.stringify({ author: 'human', body: answer, entry_kind: 'comment' })
        });
      }
      const r = await api(`/api/tasks/${encodeURIComponent(t.task_id)}/transition`, {
        method: 'POST',
        body: JSON.stringify({ status: nextSt, actor: 'human' })
      });
      t.block_reason = null;
      const wCnt = rfWaitingTasks.length;
      const msg = wCnt > 0
        ? `막힘을 풀었어요 · 기다리던 할일 ${wCnt}개가 움직여요`
        : `막힘을 풀었어요 · '${truncText(t.title || '할일', 20)}' 다시 할 일로 옮겼어요`;
      toast(msg, 'ok', undoToastAction(r?._undoEntryId));
      await refreshAll();
      const fresh = (state.tasks || []).find(x => x && x.task_id === t.task_id);
      if (fresh) await openTaskInspector(fresh, opts);
    };
    const topUnbInp = document.getElementById('inspTopUnblockInp');
    const topUnbBtn = document.getElementById('btnTopUnblockSubmit');
    const topUnbErr = document.getElementById('inspTopUnblockErr');
    topUnbInp?.addEventListener('input', () => {
      const footInp = document.getElementById('inspFootUnblockInp');
      if (footInp) footInp.value = topUnbInp.value;
      if (topUnbErr) { topUnbErr.textContent = ''; topUnbErr.hidden = true; }
    });
    const runTopUnblock = async () => {
      if (topUnbErr) { topUnbErr.textContent = ''; topUnbErr.hidden = true; }
      if (topUnbBtn) topUnbBtn.disabled = true;
      try {
        await submitInlineUnblock(topUnbInp ? topUnbInp.value : '');
      } catch (err) {
        if (topUnbErr) { topUnbErr.textContent = String((err && err.message) || '막힘을 풀지 못했어요.'); topUnbErr.hidden = false; }
        if (topUnbBtn && topUnbBtn.isConnected) topUnbBtn.disabled = false;
      }
    };
    topUnbBtn?.addEventListener('click', runTopUnblock);
    topUnbInp?.addEventListener('keydown', ev => {
      const ime = (typeof isImeComposing === 'function') ? isImeComposing(ev) : Boolean(ev && (ev.isComposing || ev.keyCode === 229 || ev.which === 229));
      if (ime) return;
      if (ev.key === 'Enter') { ev.preventDefault(); runTopUnblock(); }
    });
    document.getElementById('btnTopReassignJump')?.addEventListener('click', () => {
      const sel = document.getElementById('taskReassignSel');
      if (sel) {
        sel.scrollIntoView({ behavior: 'smooth', block: 'center' });
        try { sel.focus(); } catch {}
      }
    });

    // [2-03]: Sticky contextual footer slot (replaces memo composer while urgent action is waiting)
    if (isBlockedTask) {
      setInspActionFooter({ kind: 'blocked', onAction: submitInlineUnblock }, { type: 'task', id: t.task_id, data: t });
    } else if (isNoProgressTask || isSilentStuckTask) {
      setInspActionFooter({
        kind: 'reassign',
        label: '다시 맡기기',
        onAction: () => {
          const sel = document.getElementById('taskReassignSel');
          if (sel) { sel.scrollIntoView({ behavior: 'smooth', block: 'center' }); try { sel.focus(); } catch {} }
        }
      }, { type: 'task', id: t.task_id, data: t });
    } else if (isUnapprovedProposal) {
      setInspActionFooter({
        kind: 'proposal_approve',
        label: '받기',
        onAction: () => { document.getElementById('btnInspProposalApprove')?.click(); }
      }, { type: 'task', id: t.task_id, data: t });
    } else {
      setInspActionFooter(null, { type: 'task', id: t.task_id, data: t });
    }

    const isDepValidationMsg = msg => /depend|cycle|순환|의존|자기\s*자신|self|short|invalid|not\s*found|찾을 수 없|유효|존재하지/i.test(String(msg || ''));
    const buildTaskPatchBody = payload => (
      t.version !== undefined && t.version !== null && Number.isFinite(Number(t.version))
        ? { ...payload, expected_version: Number(t.version) }
        : payload
    );
    const showInlineTaskErr = (elId, msg) => {
      const box = document.getElementById(elId);
      if (!box) return;
      if (msg) {
        box.textContent = String(msg);
        box.hidden = false;
      } else {
        box.textContent = '';
        box.hidden = true;
      }
    };
    const TASK_FORM_FIELDS = [
      { key: 'title', id: 'itTitle', norm: v => String(v ?? '').trim(), fromTask: tk => String(tk.title ?? '') },
      { key: 'start_at', id: 'itStart', norm: v => String(v ?? '').trim(), fromTask: tk => fmtIsoInput(tk.start_at) },
      { key: 'due_at', id: 'itDue', norm: v => String(v ?? '').trim(), fromTask: tk => fmtIsoInput(tk.due_at) },
      { key: 'depends_on', id: 'itDeps', norm: v => String(v ?? '').split(',').map(s => s.trim()).filter(Boolean).join(','), fromTask: tk => parseList(tk.depends_on).join(', ') },
      { key: 'parent_task_id', id: 'itParent', norm: v => String(v ?? '').trim(), fromTask: tk => String(tk.parent_task_id ?? '') },
      { key: 'assignee_id', id: 'itAssignee', norm: v => String(v ?? '').trim(), fromTask: tk => getTaskAssigneeValue(tk) },
      { key: 'milestone_id', id: 'itMilestone', norm: v => String(v ?? '').trim(), fromTask: tk => String(tk.milestone_id ?? '') },
      { key: 'priority', id: 'itPrio', norm: v => String(v ?? '').trim(), fromTask: tk => String(tk.priority ?? 'P1') },
      { key: 'description', id: 'itDesc', norm: v => String(v ?? '').trim(), fromTask: tk => String(tk.description ?? '') },
      { key: 'spec_path', id: 'itSpecPath', norm: v => String(v ?? '').trim(), fromTask: tk => String(tk.spec_path ?? '') },
      { key: 'spec_url', id: 'itSpecUrl', norm: v => String(v ?? '').trim(), fromTask: tk => String(tk.spec_url ?? '') },
      { key: 'issue_number', id: 'itIssueNum', norm: v => String(v ?? '').trim(), fromTask: tk => (tk.issue_number === null || tk.issue_number === undefined ? '' : String(tk.issue_number)) },
      { key: 'issue_url', id: 'itIssueUrl', norm: v => String(v ?? '').trim(), fromTask: tk => String(tk.issue_url ?? '') }
    ];
    const snapshotTaskBaseline = tk => {
      const snap = {};
      for (const f of TASK_FORM_FIELDS) snap[f.key] = f.fromTask(tk);
      return snap;
    };
    let formBaseline = snapshotTaskBaseline(t);

    const handleTaskConflictReload = async (errSlotId, pendingCriteria) => {
      const conflictMsg = '그사이 바뀌었어요';
      showInlineTaskErr(errSlotId, conflictMsg);
      toast(`${conflictMsg} — 입력한 내용은 유지하고 최신 버전으로 맞췄습니다.`, 'warn');
      // Capture which fields the user actually edited relative to the opened baseline
      const dirtyKeys = new Set();
      for (const f of TASK_FORM_FIELDS) {
        const el = document.getElementById(f.id);
        if (!el) continue;
        if (f.norm(el.value) !== f.norm(formBaseline[f.key])) {
          dirtyKeys.add(f.key);
        }
      }
      await refreshAll();
      const fresh = (state.tasks || []).find(x => x.task_id === t.task_id);
      if (!fresh) return;
      // Advance stored task & expected_version to the latest server revision
      Object.assign(t, fresh);
      const nextBaseline = snapshotTaskBaseline(fresh);
      for (const f of TASK_FORM_FIELDS) {
        const el = document.getElementById(f.id);
        if (!el) continue;
        if (f.id === 'itAssignee') {
          const targetVal = dirtyKeys.has(f.key) ? String(el.value ?? '').trim() : nextBaseline[f.key];
          el.innerHTML = buildAssigneeSelectOptionsHtml(
            fresh.project_id || t.project_id || state.projectId,
            targetVal,
            { unassignedLabel: '담당 없음' }
          );
          el.value = targetVal;
          continue;
        }
        if (dirtyKeys.has(f.key)) continue;
        el.value = nextBaseline[f.key];
      }
      formBaseline = nextBaseline;
      // Preserve pending acceptance_criteria attempt when 409 occurred on checklist edit
      const srcAc = Array.isArray(pendingCriteria)
        ? pendingCriteria
        : (Array.isArray(fresh.acceptance_criteria) ? fresh.acceptance_criteria : []);
      uxiAcItems.length = 0;
      srcAc.filter(i => i && i.text).forEach(i => uxiAcItems.push({ ...i }));
      t.checklist_done = uxiAcItems.filter(i => i.done).length;
      t.checklist_total = uxiAcItems.length;
      uxiRefreshChecklist();
      const headTitle = document.getElementById('inspTitle');
      if (headTitle && !dirtyKeys.has('title')) {
        headTitle.textContent = t.title;
      }
      showInlineTaskErr(errSlotId, conflictMsg);
    };

    document.getElementById('btnSaveTaskInsp').addEventListener('click', async () => {
      showInlineTaskErr('itDepsErr', '');
      showInlineTaskErr('taskSaveInlineErr', '');
      try {
        const deps = document.getElementById('itDeps').value.split(',').map(s => s.trim()).filter(Boolean);
        const assigneePatch = buildAssigneePatchPayload(document.getElementById('itAssignee').value);
        const r = await api(`/api/tasks/${encodeURIComponent(t.task_id)}`, {
          method: 'PATCH',
          body: JSON.stringify(buildTaskPatchBody({
            title: document.getElementById('itTitle').value.trim(),
            start_at: parseIsoDateMs(document.getElementById('itStart').value, false),
            due_at: parseIsoDateMs(document.getElementById('itDue').value, true),
            depends_on: deps,
            parent_task_id: document.getElementById('itParent').value.trim() || null,
            ...assigneePatch,
            milestone_id: document.getElementById('itMilestone')?.value || null,
            priority: document.getElementById('itPrio').value,
            description: document.getElementById('itDesc').value.trim(),
            spec_path: document.getElementById('itSpecPath').value.trim() || null,
            spec_url: document.getElementById('itSpecUrl').value.trim() || null,
            issue_number: document.getElementById('itIssueNum').value ? Number(document.getElementById('itIssueNum').value) : null,
            issue_url: document.getElementById('itIssueUrl').value.trim() || null
          }))
        });
        if (r && typeof r === 'object') {
          if (r.version !== undefined && r.version !== null) t.version = r.version;
          const savedSnap = {};
          for (const f of TASK_FORM_FIELDS) {
            const el = document.getElementById(f.id);
            savedSnap[f.key] = el ? el.value : f.fromTask(t);
          }
          formBaseline = savedSnap;
        }
        toast('할일이 저장되었습니다.', 'ok', undoToastAction(r?._undoEntryId));
        await refreshAll();
      } catch (err) {
        if (err && err.status === 409) {
          await handleTaskConflictReload('taskSaveInlineErr');
          return;
        }
        const msg = String(err?.message || '저장에 실패했습니다.');
        showInlineTaskErr('taskSaveInlineErr', msg);
        if (isDepValidationMsg(msg)) {
          showInlineTaskErr('itDepsErr', msg);
          document.getElementById('itDeps')?.focus();
        }
        toast(msg, 'err');
      }
    });
    const showInlineAssignRunPrompt = (initialErr = '') => {
      const box = document.getElementById('taskAssignRunPrompt');
      const errBox = document.getElementById('taskAssignRunErr');
      if (box) box.hidden = false;
      if (errBox) {
        errBox.textContent = initialErr;
        errBox.hidden = !initialErr;
      }
      document.getElementById('taskAssignRunSel')?.focus();
    };
    const handleInspDone = async () => {
      showInlineTaskErr('taskTransitionInlineErr', '');
      try {
        const r = await api(`/api/tasks/${encodeURIComponent(t.task_id)}/transition`, {
          method: 'POST', body: JSON.stringify({ status: 'done', actor: 'human' })
        });
        toast('완료 처리되었습니다.', 'ok', undoToastAction(r?._undoEntryId));
        await refreshAll();
      } catch (err) {
        const msg = String(err?.message || '완료 처리에 실패했습니다.');
        showInlineTaskErr('taskTransitionInlineErr', msg);
        toast(msg, 'err');
      }
    };
    document.getElementById('btnDoneTaskInsp')?.addEventListener('click', handleInspDone);
    document.getElementById('btnQuickDoneTaskInsp')?.addEventListener('click', handleInspDone);
    document.getElementById('btnInspViewInTasks')?.addEventListener('click', async () => {
      if (isMobileViewport() && typeof closeMobInspectorSheet === 'function') closeMobInspectorSheet();
      await openRef({ kind: 'task', id: t.task_id });
    });
    document.querySelector('[data-insp-due-pop]')?.addEventListener('click', e => {
      e.preventDefault();
      e.stopPropagation();
      if (typeof openTaskDuePopover === 'function') {
        openTaskDuePopover(e.currentTarget, t, {
          onDone: async fresh => {
            if (fresh) await openTaskInspector(fresh, opts);
          }
        });
      }
    });
    document.getElementById('btnUnblockTaskInsp')?.addEventListener('click', () => {
      openUnblockModal(t, {
        onDone: async () => {
          const fresh = (state.tasks || []).find(x => x && x.task_id === t.task_id);
          if (fresh) await openTaskInspector(fresh, opts);
        }
      });
    });
    document.getElementById('btnInspProposalApprove')?.addEventListener('click', async e => {
      const btn = e.currentTarget;
      const errBox = document.getElementById('inspProposalErr');
      if (errBox) { errBox.textContent = ''; errBox.hidden = true; }
      btn.disabled = true;
      try {
        await api(`/api/tasks/${encodeURIComponent(t.task_id)}/approve-proposal`, {
          method: 'POST',
          body: JSON.stringify({})
        });
        const needsOwner = !t.assignee_id && !t.assignee_person_id;
        if (needsOwner) {
          toast('제안을 받았어요 · 할일 담당자가 아직 없어요', 'ok', {
            label: '맡기기',
            onClick: () => {
              const sel = document.getElementById('taskReassignSel');
              if (sel) { sel.scrollIntoView({ behavior: 'smooth', block: 'center' }); try { sel.focus(); } catch {} }
            }
          });
        } else {
          toast(`제안을 받았어요 · '${truncText(t.title || '할일', 20)}' 진행 목록에 올렸어요`, 'ok');
        }
        await refreshAll();
        const fresh = (state.tasks || []).find(x => x && x.task_id === t.task_id);
        if (fresh) await openTaskInspector(fresh, opts);
      } catch (err) {
        const msg = String((err && err.message) || '제안을 받지 못했어요.');
        if (errBox) { errBox.textContent = msg; errBox.hidden = false; }
        toast(msg, 'err');
        btn.disabled = false;
      }
    });
    document.getElementById('btnInspProposalRejectToggle')?.addEventListener('click', () => {
      const box = document.getElementById('inspProposalRejectBox');
      if (box) {
        box.hidden = !box.hidden;
        if (!box.hidden) document.getElementById('inspProposalRejectInput')?.focus();
      }
    });
    document.getElementById('inspProposalRejectInput')?.addEventListener('keydown', ev => {
      const ime = (typeof isImeComposing === 'function') ? isImeComposing(ev) : Boolean(ev && (ev.isComposing || ev.keyCode === 229 || ev.which === 229));
      if (ime) return;
      if (ev.key === 'Enter') {
        ev.preventDefault();
        document.getElementById('btnInspProposalRejectSubmit')?.click();
      } else if (ev.key === 'Escape') {
        ev.preventDefault();
        const box = document.getElementById('inspProposalRejectBox');
        if (box) box.hidden = true;
      }
    });
    document.getElementById('btnInspProposalRejectSubmit')?.addEventListener('click', async e => {
      const btn = e.currentTarget;
      const errBox = document.getElementById('inspProposalErr');
      const reason = String(document.getElementById('inspProposalRejectInput')?.value || '').trim();
      if (errBox) { errBox.textContent = ''; errBox.hidden = true; }
      btn.disabled = true;
      try {
        if (typeof rejectTaskProposal === 'function') {
          await rejectTaskProposal(t.task_id, reason, t.title);
        } else {
          await api(`/api/tasks/${encodeURIComponent(t.task_id)}/transition`, {
            method: 'POST',
            body: JSON.stringify({ status: 'cancelled', actor: 'human', close_reason: reason || '제안을 받지 않았어요' })
          });
          toast(`"${truncText(t.title || '할일', 22)}" 제안을 받지 않기로 했어요.`, 'ok');
          await refreshAll();
        }
        const fresh = (state.tasks || []).find(x => x && x.task_id === t.task_id);
        if (fresh) await openTaskInspector(fresh, opts);
      } catch (err) {
        const msg = String((err && err.message) || '처리에 실패했어요.');
        if (errBox) { errBox.textContent = msg; errBox.hidden = false; }
        toast(msg, 'err');
        btn.disabled = false;
      }
    });
    document.getElementById('btnCancelTaskInsp')?.addEventListener('click', () => {
      if (typeof openCancelTaskModal === 'function') {
        openCancelTaskModal(t, {
          onDone: async () => {
            const fresh = (state.tasks || []).find(x => x.task_id === t.task_id);
            if (fresh) await openTaskInspector(fresh);
          }
        });
      }
    });
    document.getElementById('btnRestoreTaskInsp')?.addEventListener('click', async () => {
      showInlineTaskErr('taskTransitionInlineErr', '');
      try {
        await api(`/api/tasks/${encodeURIComponent(t.task_id)}/transition`, {
          method: 'POST',
          body: JSON.stringify({ status: 'queued', actor: 'human' })
        });
        toast('할일을 대기 목록으로 다시 살렸어요.', 'ok');
        await refreshAll();
        const fresh = (state.tasks || []).find(x => x.task_id === t.task_id);
        if (fresh) await openTaskInspector(fresh);
      } catch (err) {
        const msg = String(err?.message || '다시 살리지 못했어요.');
        showInlineTaskErr('taskTransitionInlineErr', msg);
        toast(msg, 'err');
      }
    });
    document.getElementById('btnTaskReassign')?.addEventListener('click', async () => {
      const sel = document.getElementById('taskReassignSel');
      const fb = document.getElementById('taskReassignFeedback');
      const btn = document.getElementById('btnTaskReassign');
      const rawVal = String((sel && sel.value) || '').trim();
      if (fb) { fb.textContent = ''; fb.hidden = true; fb.style.color = ''; }
      if (btn) btn.disabled = true;
      try {
        const res = await assignTaskToTarget(t, rawVal);
        if (res && res.version !== undefined && res.version !== null) t.version = res.version;
        const parsed = parseAssigneeSelection(rawVal);
        if (parsed.kind === 'human') {
          const personName = resolveHandoffPersonName(parsed.assignee_person_id);
          toast(`담당을 ${personName}님으로 바꿨어요.`, 'ok', undoToastAction(res?._undoEntryId));
        } else {
          const destLabel = parsed.kind === 'agent'
            ? resolvePeerDisplayName(parsed.assignee_id)
            : '아무나 (담당 비우기)';
          toast(`담당을 ${destLabel}(으)로 바꿨어요.`, 'ok', undoToastAction(res?._undoEntryId));
        }
        await refreshAll();
        const fresh = (state.tasks || []).find(x => x.task_id === t.task_id);
        if (fresh) await openTaskInspector(fresh);
      } catch (err) {
        const msg = (err && err.status === 409) ? '그사이 바뀌었어요. 다시 시도해 주세요.' : String(err?.message || '담당을 바꾸지 못했어요.');
        if (fb) { fb.textContent = msg; fb.style.color = 'var(--red)'; fb.hidden = false; }
        toast(msg, 'err');
      } finally {
        if (btn && btn.isConnected) btn.disabled = false;
      }
    });
    document.getElementById('btnStartTaskInsp')?.addEventListener('click', async () => {
      showInlineTaskErr('taskTransitionInlineErr', '');
      try {
        const r = await transitionTaskWithAssigneeGuard(t, 'running', {
          onNeedAssignee: (_tk, serverMsg) => showInlineAssignRunPrompt(serverMsg || ''),
          onSuccess: async res => {
            if (res && res.version !== undefined && res.version !== null) t.version = res.version;
            toast(`${t.title} → 하는 중 시작됨`, 'ok', undoToastAction(res?._undoEntryId));
            await refreshAll();
            const fresh = (state.tasks || []).find(x => x.task_id === t.task_id);
            if (fresh) await openTaskInspector(fresh);
          }
        });
        if (r && r.prompted) return;
      } catch (err) {
        const msg = String(err?.message || '시작 처리에 실패했습니다.');
        showInlineTaskErr('taskTransitionInlineErr', msg);
        toast(msg, 'err');
      }
    });
    document.getElementById('btnTaskAssignRunCancel')?.addEventListener('click', () => {
      const box = document.getElementById('taskAssignRunPrompt');
      if (box) box.hidden = true;
      showInlineTaskErr('taskAssignRunErr', '');
    });
    document.getElementById('btnTaskAssignAndRun')?.addEventListener('click', async () => {
      const sel = document.getElementById('taskAssignRunSel');
      const rawVal = String((sel && sel.value) || '').trim();
      const parsed = parseAssigneeSelection(rawVal);
      if (!parsed.kind) {
        showInlineTaskErr('taskAssignRunErr', '누가 할지 먼저 정해 주세요.');
        sel?.focus();
        return;
      }
      showInlineTaskErr('taskAssignRunErr', '');
      const btn = document.getElementById('btnTaskAssignAndRun');
      if (btn) btn.disabled = true;
      try {
        const r = await api(`/api/tasks/${encodeURIComponent(t.task_id)}/transition`, {
          method: 'POST',
          body: JSON.stringify({ status: 'running', actor: 'human', ...buildAssigneePatchPayload(rawVal) })
        });
        const label = parsed.kind === 'human'
          ? lookupPersonDisplayName(parsed.assignee_person_id)
          : resolvePeerDisplayName(parsed.assignee_id);
        toast(`${t.title} · ${label} 담당으로 시작했습니다`, 'ok', undoToastAction(r?._undoEntryId));
        await refreshAll();
        const fresh = (state.tasks || []).find(x => x.task_id === t.task_id);
        if (fresh) await openTaskInspector(fresh);
      } catch (err) {
        showInlineTaskErr('taskAssignRunErr', String(err?.message || '시작 처리에 실패했습니다.'));
      } finally {
        if (btn && btn.isConnected) btn.disabled = false;
      }
    });

    // ---- BB-11: 실패 턴 1클릭 복구 (이어하기 · 재전송) ----
    document.getElementById('btnTaskTurnContinue')?.addEventListener('click', async () => {
      const btn = document.getElementById('btnTaskTurnContinue');
      if (btn) btn.disabled = true;
      try {
        await recoverTaskContinue(t);
        const updated = (state.tasks || []).find(x => x.task_id === t.task_id);
        if (updated) await openTaskInspector(updated);
      } catch { /* recoverTaskContinue 내부에서 toast 처리 */ }
      finally { if (btn && btn.isConnected) btn.disabled = false; }
    });
    document.getElementById('btnTaskTurnResend')?.addEventListener('click', async () => {
      const btn = document.getElementById('btnTaskTurnResend');
      if (btn) btn.disabled = true;
      try {
        await recoverTaskResend(t);
        const updated = (state.tasks || []).find(x => x.task_id === t.task_id);
        if (updated) await openTaskInspector(updated);
      } catch { /* recoverTaskResend 내부에서 toast 처리 */ }
      finally { if (btn && btn.isConnected) btn.disabled = false; }
    });

    // ---- UXI-R03/R04: 상세·설계·이슈 편집 진입 · 체크리스트 · 이력 등록 · 통합 타임라인 ----
    const uxiOpenEditForm = focusId => {
      const disc = document.querySelector('#inspBody details.mob-edit-disclosure');
      if (disc) disc.open = true;
      const field = focusId ? document.getElementById(focusId) : null;
      if (field) {
        requestAnimationFrame(() => { field.scrollIntoView({ behavior: 'smooth', block: 'center' }); try { field.focus(); } catch {} });
      } else if (disc) {
        requestAnimationFrame(() => disc.scrollIntoView({ behavior: 'smooth', block: 'start' }));
      }
    };
    document.getElementById('btnUxiDescEdit')?.addEventListener('click', () => uxiOpenEditForm('itDesc'));
    document.getElementById('btnUxiDocLink')?.addEventListener('click', () => uxiOpenEditForm('itSpecPath'));

    const uxiRefreshChecklist = () => {
      const rows = document.getElementById('uxiChecklistRows');
      if (rows) rows.innerHTML = uxiAcItems.length ? uxiChecklistRowsHtml() : '<div class="muted" style="font-size:12px">등록된 완료 기준이 없습니다. 아래에서 추가하세요.</div>';
      const cnt = document.getElementById('uxiAcCnt');
      if (cnt) cnt.textContent = `${uxiAcItems.filter(i => i.done).length}/${uxiAcItems.length}`;
    };
    const uxiPatchCriteria = async next => {
      const r = await api(`/api/tasks/${encodeURIComponent(t.task_id)}`, {
        method: 'PATCH',
        body: JSON.stringify(buildTaskPatchBody({ acceptance_criteria: next }))
      });
      if (r && r.version !== undefined && r.version !== null) t.version = r.version;
      const applied = Array.isArray(r?.acceptance_criteria) ? r.acceptance_criteria : next;
      t.acceptance_criteria = applied;
      uxiAcItems.length = 0;
      applied.filter(i => i && i.text).forEach(i => uxiAcItems.push(i));
      t.checklist_done = uxiAcItems.filter(i => i.done).length;
      t.checklist_total = uxiAcItems.length;
      return r;
    };
    document.getElementById('uxiChecklist')?.addEventListener('change', async ev => {
      const cb = ev.target.closest('input[type="checkbox"][data-uxi-ac-idx]');
      if (!cb) return;
      const idx = Number(cb.dataset.uxiAcIdx);
      const nextAc = uxiAcItems.map((it, i) => (i === idx ? { ...it, done: cb.checked } : { ...it }));
      showInlineTaskErr('uxiAcInlineErr', '');
      try {
        const r = await uxiPatchCriteria(nextAc);
        cb.closest('.uxi-check-row')?.classList.toggle('is-done', cb.checked);
        uxiRefreshChecklist();
        toast('완료 기준이 갱신되었습니다.', 'ok', undoToastAction(r?._undoEntryId));
        renderMainView();
      } catch (err) {
        if (err && err.status === 409) {
          await handleTaskConflictReload('uxiAcInlineErr', nextAc);
          return;
        }
        cb.checked = !cb.checked;
        const msg = String(err?.message || '완료 기준 갱신 실패');
        showInlineTaskErr('uxiAcInlineErr', msg);
        toast(msg, 'err');
      }
    });
    document.getElementById('btnUxiAcAdd')?.addEventListener('click', async () => {
      const inp = document.getElementById('uxiAcNewInp');
      const txt = (inp?.value || '').trim();
      if (!txt) return toast('완료 기준 내용을 입력하세요.', 'err');
      const nextAc = [...uxiAcItems.map(it => ({ ...it })), { id: `ac-${uxiAcItems.length + 1}`, text: txt, done: false }];
      showInlineTaskErr('uxiAcInlineErr', '');
      try {
        const r = await uxiPatchCriteria(nextAc);
        if (inp) inp.value = '';
        uxiRefreshChecklist();
        toast('완료 기준이 추가되었습니다.', 'ok', undoToastAction(r?._undoEntryId));
        renderMainView();
      } catch (err) {
        if (err && err.status === 409) {
          await handleTaskConflictReload('uxiAcInlineErr', nextAc);
          return;
        }
        const msg = String(err?.message || '완료 기준 추가 실패');
        showInlineTaskErr('uxiAcInlineErr', msg);
        toast(msg, 'err');
      }
    });

    document.querySelectorAll('#inspBody [data-uxi-spec][data-copy-text]').forEach(elm => elm.addEventListener('click', async e => {
      e.preventDefault();
      const txt = elm.dataset.copyText || '';
      try { await navigator.clipboard.writeText(txt); toast(`설계 경로가 복사되었습니다: ${txt}`, 'ok'); }
      catch { toast(txt, 'info'); }
    }));
    document.querySelectorAll('#inspBody [data-uxi-issue][data-copy-text]').forEach(elm => elm.addEventListener('click', async e => {
      e.preventDefault();
      const txt = elm.dataset.copyText || '';
      try { await navigator.clipboard.writeText(txt); toast(`이슈 번호가 복사되었습니다: #${txt}`, 'ok'); }
      catch { toast(`#${txt}`, 'info'); }
    }));

    // 통합 타임라인 (댓글·작업이력 / 감사 / 증거)
    let uxiTlEntries = [];
    let uxiTlFilter = 'all';
    let uxiTlOffset = 0;
    let uxiTlTotal = 0;
    let uxiTlHasMore = false;
    let uxiTlLoadingMore = false;
    let uxiTlMoreErr = '';
    const uxiTlKindMeta = {
      worklog: { label: '작업 이력', cls: 'k-worklog' },
      comment: { label: '코멘트', cls: 'k-comment' },
      blocker: { label: '차단 사유', cls: 'k-blocker' },
      decision: { label: '결정 메모', cls: 'k-decision' }
    };
    const uxiAuditCopy = a => {
      const d = (a.detail && typeof a.detail === 'object' && !Array.isArray(a.detail)) ? a.detail : {};
      const actor = esc(a.actor || '시스템');
      switch (a.event) {
        case 'transition': return `${actor}님이 상태를 ${esc(d.from || '-')} → ${esc(d.to || '-')}(으)로 변경`;
        case 'created': return `${actor}님이 할일을 생성 (${esc(d.status || 'queued')})`;
        case 'evidence_verified': return `${actor}님이 증거 검증 · 판정 ${esc(d.decision || '-')} · PR #${esc(d.pr_number || '-')}`;
        case 'rework_requested': return `${actor}님이 재작업 요청 (${esc(d.reworks ?? '?')}회) — ${esc(d.reason || '')}`;
        case 'dependency_wait': return `${actor} · 먼저 끝날 할일 완료 대기 중`;
        case 'area_violation_detected': return `${actor} · 영역 경계 위반 감지 (PR #${esc(d.pr_number || '-')}, ${esc(d.file || '')})`;
        default: return `${actor} · ${esc(a.event || '')}`;
      }
    };
    const renderUxiTimeline = (preserveScroll) => {
      const tl = document.getElementById('taskUnifiedTimeline');
      if (!tl) return;
      const prevList = preserveScroll ? tl.querySelector('.uxi-tl-list') : null;
      const prevScrollTop = prevList ? prevList.scrollTop : 0;
      let entries = uxiTlEntries;
      // 이력·댓글: 사람/에이전트가 남긴 모든 종류 (audit·evidence 제외)
      if (uxiTlFilter === 'entries') entries = entries.filter(e => e.type !== 'audit' && e.type !== 'evidence');
      else if (uxiTlFilter === 'audit') entries = entries.filter(e => e.type === 'audit');
      else if (uxiTlFilter === 'evidence') entries = entries.filter(e => e.type === 'evidence');
      const moreHtml = buildHistoryMoreBarHtml({
        offset: uxiTlHasMore ? uxiTlOffset : 0,
        loading: uxiTlLoadingMore,
        errMsg: uxiTlMoreErr,
        barId: 'taskTlMoreBar'
      });
      if (!entries.length) {
        const emptyMsg = uxiTlHasMore && uxiTlOffset > 0
          ? '현재 불러온 기록에는 해당 활동이 없습니다. 이전 기록을 더 불러와보세요.'
          : '아직 기록이 없어요. 아래에서 첫 한마디를 남겨 보세요.';
        tl.innerHTML = `${moreHtml}<div class="muted" style="font-size:12px">${emptyMsg}</div>`;
      } else {
        tl.innerHTML = `${moreHtml}${renderTaskUnifiedTimeline(entries)}`;
      }
      if (preserveScroll) {
        const nextList = tl.querySelector('.uxi-tl-list');
        if (nextList) nextList.scrollTop = prevScrollTop;
      }
      tl.querySelector('[data-history-more]')?.addEventListener('click', loadOlderUxiTimeline);
      tl.querySelectorAll('[data-uxi-tl-copy]').forEach(b => b.addEventListener('click', async () => {
        try { await navigator.clipboard.writeText(b.dataset.uxiTlCopy || ''); toast(`복사됨: ${b.dataset.uxiTlCopy}`, 'ok'); }
        catch { toast(b.dataset.uxiTlCopy, 'info'); }
      }));
    };
    const loadOlderUxiTimeline = async () => {
      if (uxiTlLoadingMore || !uxiTlHasMore || uxiTlOffset <= 0) return;
      const startTl = document.getElementById('taskUnifiedTimeline');
      const { prevOffset, prevLimit } = calcPrevHistoryPage(uxiTlOffset);
      uxiTlLoadingMore = true;
      uxiTlMoreErr = '';
      renderUxiTimeline(true);
      try {
        const r = await api(`/api/tasks/${encodeURIComponent(t.task_id)}/timeline?offset=${prevOffset}&limit=${prevLimit}`);
        const page = parsePagedHistoryResponse(r, 'entries');
        uxiTlEntries = dedupeInspHistoryEntries(prependUniqueHistory(page.items, uxiTlEntries, 'timeline'), 'timeline');
        uxiTlTotal = Math.max(uxiTlTotal, page.total);
        uxiTlOffset = page.hasMore ? Math.min(prevOffset, page.offset) : 0;
        uxiTlHasMore = uxiTlOffset > 0;
      } catch (err) {
        uxiTlMoreErr = String(err?.message || '이전 기록을 불러오지 못했습니다.');
      } finally {
        uxiTlLoadingMore = false;
        const curTl = document.getElementById('taskUnifiedTimeline');
        if (curTl && curTl === startTl && curTl.isConnected) renderUxiTimeline(true);
      }
    };
    const loadUxiTimeline = async () => {
      uxiTlLoadingMore = false;
      uxiTlMoreErr = '';
      try {
        const r = await api(`/api/tasks/${encodeURIComponent(t.task_id)}/timeline`);
        const page = parsePagedHistoryResponse(r, 'entries');
        let merged = prependUniqueHistory(page.items, [], 'timeline');
        if (rfThreads.length) {
          const threadResults = await Promise.allSettled(
            rfThreads.slice(0, 5).map(th => api(`/api/threads/${encodeURIComponent(th.thread_id)}`))
          );
          const extra = [];
          threadResults.forEach((res, idx) => {
            if (res.status !== 'fulfilled' || !res.value) return;
            const th = rfThreads[idx];
            const cmts = Array.isArray(res.value.comments) ? res.value.comments : [];
            cmts.forEach(c => {
              if (!c || !c.body) return;
              extra.push({
                ...c,
                type: 'comment',
                entry_kind: c.entry_kind || 'decision',
                created_at: c.created_at || c.at || 0,
                _thread_title: th && th.title ? th.title : '논의'
              });
            });
          });
          if (extra.length) merged = merged.concat(extra);
        }
        uxiTlEntries = dedupeInspHistoryEntries(merged, 'timeline');
        uxiTlTotal = Math.max(page.total, uxiTlEntries.length);
        uxiTlOffset = page.offset;
        uxiTlHasMore = page.hasMore;
        renderUxiTimeline(false);
      } catch {
        const tl = document.getElementById('taskUnifiedTimeline');
        if (tl) tl.innerHTML = '<div class="muted" style="font-size:12px">기록을 불러올 수 없습니다.</div>';
      }
    };
    document.querySelectorAll('#inspBody [data-tl-filter]').forEach(b => b.addEventListener('click', () => {
      uxiTlFilter = b.dataset.tlFilter || 'all';
      document.querySelectorAll('#inspBody [data-tl-filter]').forEach(x => x.classList.toggle('active', x === b));
      renderUxiTimeline();
    }));
    const uxiWlForm = document.getElementById('taskWorklogForm');
    uxiWlForm?.querySelectorAll('[data-wl-kind]').forEach(b => b.addEventListener('click', () => {
      const hidden = uxiWlForm.querySelector('[name="entry_kind"]');
      if (hidden) hidden.value = b.dataset.wlKind || 'comment';
      uxiWlForm.querySelectorAll('[data-wl-kind]').forEach(x => {
        const on = x === b;
        x.classList.toggle('active', on);
        x.setAttribute('aria-pressed', on ? 'true' : 'false');
      });
    }));
    uxiWlForm?.addEventListener('submit', async ev => {
      ev.preventDefault();
      const body = (uxiWlForm.querySelector('[name="body"]')?.value || '').trim();
      if (!body) return toast('내용을 입력하세요.', 'err');
      const entryKind = uxiWlForm.querySelector('[name="entry_kind"]')?.value || 'comment';
      const evidenceRef = (uxiWlForm.querySelector('[name="evidence_ref"]')?.value || '').trim() || null;
      const submitBtn = uxiWlForm.querySelector('.uxi-wl-submit');
      if (submitBtn) submitBtn.disabled = true;
      try {
        await api(`/api/tasks/${encodeURIComponent(t.task_id)}/comments`, {
          method: 'POST',
          body: JSON.stringify({ author: state.currentUser || '대표', body, entry_kind: entryKind, evidence_ref: evidenceRef })
        });
        const bodyEl = uxiWlForm.querySelector('[name="body"]');
        const refEl = uxiWlForm.querySelector('[name="evidence_ref"]');
        if (bodyEl) bodyEl.value = '';
        if (refEl) refEl.value = '';
        t.comment_count = (Number(t.comment_count) || 0) + 1;
        toast('남겼어요', 'ok');
        await loadUxiTimeline();
        renderMainView();
      } catch (err) { toast(err.message, 'err'); }
      finally { if (submitBtn && submitBtn.isConnected) submitBtn.disabled = false; }
    });
    loadUxiTimeline();
    if (opts && opts.focusTimeline) {
      requestAnimationFrame(() => {
        const tl = document.getElementById('taskUnifiedTimeline');
        if (tl) tl.scrollIntoView({ behavior: 'smooth', block: 'start' });
      });
    }

    await loadPagedAuditLog({
      taskId: t.task_id,
      boxId: 'taskAuditBox',
      slotId: 'taskAuditMoreSlot',
      emptyText: '감사 로그 없음',
      renderRow: a => `<div class="term-line"><span style="color:#94a3b8">${fmtDate(a.at)}</span><span>${formatTaskAuditEntry(a)}</span></div>`
    });
  }

  async function openInflightInspector(item) {
    const p2p = item.path_to_production || [];
    // ---- v0.2.8: 통일된 상단 요약 (데스크톱·모바일 공통) + 빈 논의 버튼 숨김 ----
    const rfArea = (state.areas || []).find(x => x.area_id === item.area_id || (item.area_name && x.name === item.area_name));
    const rfTask = (state.tasks || []).find(x => x.task_id === item.id);
    const rfMilestone = rfTask ? inspFindAllMilestones().find(x => x.milestone_id === rfTask.milestone_id) : null;
    const linkedThreads = inspFindLinkedThreads({ taskId: item.id, prNumber: item.pr_number, threadId: item.thread_id });
    const firstLinkedThread = linkedThreads[0] || null;
    const doorLabel = item.merge_danger_door === 'one-way' ? '승인 필수' : '자동 가능';
    const doorCls = item.merge_danger_door === 'one-way' ? 'danger' : 'ok';
    const mergeReady = isPrMergeReady(item, item.section);
    const prMerged = isMergedPrItem(item, item.section);
    const needYouKo = mergeReady
      ? '병합만 하면 끝나요'
      : String(item.need_you_reason || '').replace(/one-way/gi, '승인 필수').replace(/two-way/gi, '자동 가능').replace(/대표\s*확인\s*필요/g, '확인할 일');
    const prAssigneeDev = item.assignee ? inspFindDeviceForAgent(item.assignee.peer_id || item.assignee.agent_id, rfTask) : null;
    const prAssigneeHtml = rfTask
      ? inspTaskAssigneeHtml(rfTask, { inline: true })
      : (item.assignee?.display_name
        ? (() => {
            const pName = resolvePeerDisplayName(item.assignee.display_name);
            const dName = prAssigneeDev ? (prAssigneeDev.display_name || '컴퓨터') : '';
            if (prAssigneeDev && String(pName).trim().toLowerCase() === String(dName).trim().toLowerCase()) {
              return inspRefBtnHtml('device', prAssigneeDev.host_id, dName, { inline: true });
            }
            return prAssigneeDev ? `${esc(pName)} <span class="muted">·</span> ${inspRefBtnHtml('device', prAssigneeDev.host_id, dName, { inline: true })}` : esc(pName);
          })()
        : '');
    const rfSummaryHtml = `
      <div class="insp-sec mob-insp-readfirst">
        <h4>핵심 요약 ${inspIdCopyBarHtml(item.id)}</h4>
        <div class="mob-rf-grid">
          ${item.pr_number ? mobReadFirstCell('PR', `<span class="badge cyan tabular-nums">#${esc(item.pr_number)}</span>`) : ''}
          ${rfArea ? mobReadFirstCell('영역', inspRefBtnHtml('area', rfArea.area_id, rfArea.name, { inline: true })) : (item.area_name ? mobReadFirstCell('영역', esc(item.area_name)) : '')}
          ${mergeReady ? mobReadFirstCell('상태', '<span class="badge ok">병합만 하면 끝나요</span>') : (prMerged ? mobReadFirstCell('상태', '<span class="badge ok">병합 완료</span>') : '')}
          ${item.merge_danger_door ? mobReadFirstCell('위험 문', `<span class="badge ${doorCls}">${esc(doorLabel)}</span>`) : ''}
          ${item.forecast_live_in_min ? mobReadFirstCell('예상 live', `<span class="badge indigo tabular-nums">+${esc(item.forecast_live_in_min)}m</span>`) : ''}
          ${rfTask ? mobReadFirstCell('할일', inspRefBtnHtml('task', rfTask.task_id, rfTask.title, { inline: true }), true) : ''}
          ${rfMilestone ? mobReadFirstCell('목표', inspRefBtnHtml('milestone', rfMilestone.milestone_id, rfMilestone.title, { inline: true }), true) : ''}
          ${prAssigneeHtml ? mobReadFirstCell('담당', prAssigneeHtml, true) : ''}
          ${item.branch ? mobReadFirstCell('브랜치', `<span class="mono">${esc(item.branch)}</span>`) : ''}
        </div>
        ${needYouKo ? `<div class="insp-reason-note">${esc(needYouKo)}</div>` : ''}
        ${linkedThreads.length ? `
          <div class="insp-summary-group">
            <div class="insp-summary-label">연결된 결정 (${linkedThreads.length})</div>
            <div class="insp-ref-list">${linkedThreads.map(th => `<div class="insp-ref-row"><div class="insp-ref-row-main"><button type="button" class="insp-ref-row-title" data-ref="${esc(`decision:${th.thread_id}`)}" title="${esc(th.title)} 열기">${esc(th.title)}</button></div><div class="insp-ref-row-meta"><span class="badge ${th.status === 'needs_human' ? 'warn' : (th.status === 'resolved' ? 'ok' : '')}">${esc(inspThreadStatusKo(th.status))}</span></div></div>`).join('')}</div>
          </div>` : ''}
      </div>
      ${mobInspJumpChipsHtml([
        rfTask ? { refKind: 'task', id: rfTask.task_id, label: '할일', title: '연결된 할일 열기' } : null,
        rfArea ? { refKind: 'area', id: rfArea.area_id, label: '영역', title: '연결된 영역 열기' } : null,
        firstLinkedThread ? { refKind: 'decision', id: firstLinkedThread.thread_id, label: '결정 열기', title: '연결된 결정 열기' } : null,
      ])}
    `;

    const prFiles = Array.isArray(item.pr_files) ? item.pr_files : [];
    const ciChecks = Array.isArray(item.ci_checks) ? item.ci_checks : [];
    const recentCommits = (Array.isArray(item.recent_commits) ? item.recent_commits : []).slice(0, 5);
    const pid = item.project_id || activeProjectIdFallback();
    const proj = (state.projects || []).find(p => p.project_id === pid);
    const ghSlug = proj && isSafeGithubSlug(proj.repo) ? proj.repo.trim() : '';
    const prUrlRaw = item.pr_url || item.pr_html_url || (ghSlug && item.pr_number ? `https://github.com/${encodeURI(ghSlug)}/pull/${Number(item.pr_number)}` : '');
    const prUrl = safeGithubPrUrl(prUrlRaw);
    const specUrl = safeHttpUrl(item.spec_url);
    const issueUrl = safeHttpUrl(item.issue_url);

    const specChip = item.spec_url
      ? (specUrl
        ? `<a class="uxi-link-chip" href="${esc(specUrl)}" target="_blank" rel="noopener noreferrer" title="연결된 설계 문서 열기">${f4Icon('file', 12)} 설계</a>`
        : `<span class="uxi-link-chip" title="안전하지 않은 설계 링크는 비활성화됨">${f4Icon('file', 12)} 설계</span>`)
      : (item.spec_path ? `<button type="button" class="uxi-link-chip" data-pr-copy="${esc(item.spec_path)}" title="설계 경로 복사: ${esc(item.spec_path)}">${f4Icon('file', 12)} 설계</button>` : '');
    const issueChip = item.issue_number
      ? (item.issue_url
        ? (issueUrl
          ? `<a class="uxi-link-chip" href="${esc(issueUrl)}" target="_blank" rel="noopener noreferrer" title="연결된 이슈 열기">#${esc(item.issue_number)}</a>`
          : `<span class="uxi-link-chip" title="안전하지 않은 이슈 링크는 비활성화됨">#${esc(item.issue_number)}</span>`)
        : `<span class="uxi-link-chip" title="연결된 이슈">#${esc(item.issue_number)}</span>`)
      : '';

    const fileStatusLabel = raw => ({
      added: '추가', modified: '수정', changed: '수정', removed: '삭제', deleted: '삭제', renamed: '이름 변경'
    }[String(raw || 'modified').toLowerCase()] || String(raw || '수정'));
    const fileRowHtml = f => {
      const name = f.filename || f.path || f.name || f.file || '-';
      const adds = Number(f.additions ?? f.adds ?? f.added ?? 0);
      const dels = Number(f.deletions ?? f.dels ?? f.deleted ?? 0);
      const violation = Boolean(f.violation || f.is_violation || f.out_of_scope);
      return `
        <div class="uxi-pr-file-row ${violation ? 'is-violation' : ''}">
          <span class="uxi-pr-file-name" title="${esc(name)}">${esc(name)}</span>
          <span class="badge ${violation ? 'danger' : 'cyan'}">${esc(fileStatusLabel(f.status))}</span>
          <span class="uxi-pr-file-diff">+${adds} -${dels}</span>
          ${violation ? `<span class="uxi-pr-violation">${f4Icon('warn', 12)} 범위 초과</span>` : ''}
        </div>`;
    };
    const cirFileBuckets = [
      { title: '구현 코드', items: [], adds: 0, dels: 0 },
      { title: '테스트', items: [], adds: 0, dels: 0 },
      { title: '문서·설정', items: [], adds: 0, dels: 0 }
    ];
    prFiles.forEach(f => {
      const name = String(f.filename || f.path || f.name || '').toLowerCase();
      const adds = Number(f.additions ?? f.adds ?? f.added ?? 0) || 0;
      const dels = Number(f.deletions ?? f.dels ?? f.deleted ?? 0) || 0;
      const isTest = /(^|\/)(tests?|__tests__|spec)\/|(^|\/)test_[^/]+\.py$|\.(test|spec|cy)\.[a-z0-9]+$|_test\.(rs|go|py|ts|js)$/.test(name);
      const isDocConfig = !isTest && /(^|\/)(docs?|\.github)\/|\.(md|mdx|json|ya?ml|toml|ini|cfg|lock)$|(^|\/)([^/]*\.)?config\.(js|ts|mjs|cjs|json|ya?ml|toml)$/.test(name);
      const bucket = isTest ? cirFileBuckets[1] : (isDocConfig ? cirFileBuckets[2] : cirFileBuckets[0]);
      bucket.items.push(f);
      bucket.adds += adds;
      bucket.dels += dels;
    });
    const fileRowsHtml = prFiles.length
      ? cirFileBuckets.filter(g => g.items.length).map(g => `<details class="cir-file-cat" open><summary><span>${esc(g.title)}</span><span>${g.items.length}개 · +${g.adds} -${g.dels}</span></summary><div class="cir-file-cat-body">${g.items.map(fileRowHtml).join('')}</div></details>`).join('')
      : '<div class="muted" style="font-size:12px">파일 목록 동기화 대기</div>';

    const ciStateOf = c => {
      const raw = String((c && (c.conclusion || c.status)) || 'pending').toLowerCase();
      const labelMap = {
        success: '통과', passing: '통과', passed: '통과', ok: '통과',
        failure: '실패', failed: '실패', error: '오류', cancelled: '취소됨', timed_out: '시간 초과', action_required: '조치 필요',
        pending: '대기', queued: '대기열', in_progress: '진행 중', neutral: '중립', skipped: '건너뜀'
      };
      if (['success', 'passing', 'passed', 'ok'].includes(raw)) return { cls: 'ok', icon: '✓', label: labelMap[raw] || '통과' };
      if (['failure', 'failed', 'error', 'cancelled', 'timed_out', 'action_required'].includes(raw)) return { cls: 'fail', icon: '✕', label: labelMap[raw] || '실패' };
      return { cls: 'pending', icon: '◌', label: labelMap[raw] || raw || '확인 중' };
    };
    const ciRowHtml = c => {
      const meta = ciStateOf(c);
      const rawUrl = c.url || c.details_url || c.html_url || c.target_url || '';
      const url = safeHttpUrl(rawUrl);
      const logLink = rawUrl
        ? (url
          ? `<a class="uxi-ci-log" href="${esc(url)}" target="_blank" rel="noopener noreferrer" title="외부 로그 열기">로그 ↗</a>`
          : `<span class="uxi-ci-log" title="안전하지 않은 외부 로그 링크는 비활성화됨">로그 ↗</span>`)
        : '';
      return `
        <div class="uxi-ci-check-row ${meta.cls}">
          <span class="uxi-ci-icon" aria-hidden="true">${meta.icon}</span>
          <span class="uxi-ci-name" title="${esc(c.name || 'CI 체크')}">${esc(c.name || 'CI 체크')}</span>
          <span class="badge ${meta.cls === 'ok' ? 'ok' : meta.cls === 'fail' ? 'danger' : 'warn'}">${esc(meta.label)}</span>
          ${logLink}
        </div>`;
    };
    const ciRowsHtml = ciChecks.length
      ? ciChecks.map(ciRowHtml).join('')
      : '<div class="muted" style="font-size:12px">CI 체크 상세 동기화 대기</div>';
    const commitRowsHtml = recentCommits.length
      ? recentCommits.map(uxiCommitDetailRowHtml).join('')
      : '<div class="muted" style="font-size:12px">포함된 커밋 동기화 대기</div>';

    const summaryTxt = String(item.pr_summary || '').trim();
    const descTxt = String(item.task_description || '').trim();
    const p2pDetailsHtml = p2p.length ? `
      <details class="insp-sec uxi-p2p-details">
        <summary>Path to Production (6단계)</summary>
        <div class="p2p-stepper">
          ${p2p.map((st, idx) => `
            <div class="p2p-step">
              <div class="p2p-dot ${esc(st.state)}">${st.state === 'done' ? '✓' : st.state === 'failed' ? '!' : idx + 1}</div>
              <div>
                <div style="font-weight:700;font-size:12px">${esc(st.label)}</div>
                <div class="mono muted" style="font-size:10px">${esc(st.detail || st.state)}</div>
              </div>
            </div>
          `).join('')}
        </div>
      </details>` : '';

    setInspector('PR 상세', item.pr_number ? `#${item.pr_number} · ${item.title}` : item.title, `
      <div class="uxi-pr-brief">
        ${rfSummaryHtml}
        <div class="insp-sec">
          <h4>변경 요약</h4>
          <div class="uxi-pr-what">${esc(summaryTxt || descTxt || item.title || '변경 요약 동기화 대기')}</div>
          ${(() => {
            if (!summaryTxt || !descTxt) return '';
            const norm = s => s.replace(/\s+/g, '').toLowerCase();
            const ns = norm(summaryTxt), nd = norm(descTxt);
            if (ns === nd || ns.includes(nd.slice(0, 24)) || nd.includes(ns.slice(0, 24))) return '';
            return `<div class="uxi-pr-what" style="margin-top:4px;color:var(--soft)">${esc(descTxt)}</div>`;
          })()}
          <div class="uxi-pr-links">
            <button type="button" class="uxi-link-chip" ${item.id ? `data-ref="${esc(`task:${item.id}`)}"` : 'data-noref="no-id"'} title="연결된 할일 상세 열기">할일 ↗</button>
            ${specChip}
            ${issueChip}
            ${firstLinkedThread ? `<button type="button" class="uxi-link-chip" data-ref="${esc(`decision:${firstLinkedThread.thread_id}`)}" title="연결된 결정·논의 열기">논의 ↗</button>` : ''}
          </div>
        </div>
        ${(() => {
          const commitCount = typeof recentCommits !== 'undefined' && Array.isArray(recentCommits) ? recentCommits.length : 0;
          const ciList = typeof ciChecks !== 'undefined' && Array.isArray(ciChecks) ? ciChecks : [];
          const ciTone = c => String((c && (c.conclusion || c.state || c.status || c.result)) || '').toLowerCase();
          const ciFail = ciList.some(c => ['failure', 'failed', 'fail', 'error', 'timed_out', 'action_required', 'cancelled', 'canceled'].includes(ciTone(c)));
          const ciPass = ciList.length > 0 && ciList.every(c => ['success', 'succeeded', 'pass', 'passed', 'ok', 'neutral', 'skipped'].includes(ciTone(c)) || (c && c.ok === true));
          const merged = item.section === 'landed' || item.status === 'merged';
          const ciDone = ciPass || mergeReady || merged;
          const ciState = ciFail ? 'is-fail' : ciDone ? 'is-done' : 'is-cur';
          const commitState = commitCount > 0 ? 'is-done' : 'is-cur';
          const reviewState = merged ? 'is-done' : item.section === 'review' ? 'is-cur' : (ciDone && !item.need_you ? 'is-done' : '');
          const decisionState = merged ? 'is-done' : item.need_you ? 'is-cur' : '';
          const mergeState = merged ? 'is-done' : (reviewState === 'is-done' && !item.need_you ? 'is-cur' : '');
          const chainSteps = [
            { label: '커밋', state: commitState, hint: commitCount > 0 ? commitCount + '개' : '대기' },
            { label: 'CI 검증', state: ciState, hint: ciFail ? '실패 감지' : ciDone ? '통과' : '진행 중' },
            { label: '리뷰', state: reviewState, hint: reviewState === 'is-done' ? '완료' : reviewState === 'is-cur' ? '검토 중' : '대기' },
            { label: '확인', state: decisionState, hint: merged ? '완료' : mergeReady ? '병합만 하면 끝나요' : item.need_you ? '확인할 일' : '대기' },
            { label: '병합', state: mergeState, hint: merged ? '완료' : mergeReady ? '준비됨' : '대기' }
          ];
          return '<div class="insp-sec"><h4>실행 체인 타임라인</h4><div class="kdx-pr-chain">' + chainSteps.map(s => '<div class="kdx-chain-node' + (s.state ? ' ' + s.state : '') + '"><b>' + esc(s.label) + '</b><span>' + esc(s.hint) + '</span></div>').join('') + '</div></div>';
        })()}
        <div class="insp-sec">
          <h4>변경 파일 (${prFiles.length}개 · +${Number(item.pr_additions || 0)} -${Number(item.pr_deletions || 0)})</h4>
          <div class="uxi-pr-file-list">${fileRowsHtml}</div>
        </div>
        <div class="insp-sec">
          <h4>CI · 검증 체크 상세</h4>
          <div class="uxi-ci-check-list">${ciRowsHtml}</div>
        </div>
        <div class="insp-sec">
          <h4>포함된 최근 커밋 <span class="badge">${recentCommits.length}건</span></h4>
          <div class="uxi-branch-commits">${commitRowsHtml}</div>
        </div>
        ${p2pDetailsHtml}
        <div class="insp-sec">
          <h4>최근 활동 로그</h4>
          <div id="infAuditMoreSlot"></div>
          <div class="term-box" id="infAuditBox" aria-busy="true"><div class="w4-skel-line" style="height:12px;width:64%;margin-bottom:5px"></div><div class="w4-skel-line" style="height:12px;width:82%"></div></div>
        </div>
        <div class="uxi-pr-actions">
          ${prUrl
            ? `<a class="btn sm primary uxi-pr-merge-btn" href="${esc(prUrl)}" target="_blank" rel="noopener noreferrer" data-pr-action="merge-github" style="min-height:44px">GitHub에서 병합하기 ↗</a>`
            : `<button type="button" class="btn sm primary uxi-pr-merge-btn" disabled aria-disabled="true" data-noref="no-github-url" title="유효한 GitHub PR 주소가 없습니다" style="min-height:44px">GitHub에서 병합하기 ↗</button>`}
          <button type="button" class="btn sm" data-pr-action="comment-toggle" style="min-height:44px">의견 남기기</button>
          <button type="button" class="btn sm ghost" data-pr-jump="task" style="min-height:44px">할일 상세</button>
          ${firstLinkedThread ? `<button type="button" class="btn sm ghost" data-ref="${esc(`decision:${firstLinkedThread.thread_id}`)}" style="min-height:44px">결정 열기</button>` : ''}
        </div>
        ${!prUrl ? '<div class="muted" data-noref="hint" style="font-size:11.5px;margin-top:4px">유효한 GitHub PR 주소(<code>https://github.com/…</code>)가 없어 바로 열 수 없어요.</div>' : ''}
        <div id="prCommentPanel" class="insp-sec" hidden>
          <h4>의견 남기기 <span class="muted" style="font-weight:400;font-size:11px">(댓글만 기록되고 병합되지는 않아요)</span></h4>
          <textarea id="prCommentBody" rows="2" placeholder="확인한 내용이나 의견을 적어 주세요..."></textarea>
          <div style="display:flex;gap:6px;margin-top:6px;align-items:center">
            <button type="button" class="btn sm primary" id="btnPrCommentSubmit" style="min-height:44px">의견 보내기</button>
            <button type="button" class="btn sm ghost" id="btnPrCommentCancel" style="min-height:44px">취소</button>
          </div>
          <div id="prCommentFeedback" class="pt-inline-err" role="status" aria-live="polite" hidden></div>
        </div>
      </div>
    `, { type: 'inflight', id: `INF:${item.id}`, title: item.title, data: item });
    bindMobInspJumpChips();

    const inspRoot = document.getElementById('inspBody');
    const openLinkedTask = async () => {
      const t = state.tasks.find(x => x.task_id === item.id) || { task_id: item.id, title: item.title, area_id: item.area_id };
      await openTaskInspector(t);
    };
    inspRoot?.querySelectorAll('[data-pr-jump="task"]').forEach(btn => btn.addEventListener('click', openLinkedTask));
    inspRoot?.querySelectorAll('[data-pr-copy]').forEach(btn => btn.addEventListener('click', async () => {
      const txt = btn.dataset.prCopy || '';
      try { await navigator.clipboard.writeText(txt); toast(`설계 경로 복사됨: ${txt}`, 'ok'); }
      catch { toast(txt, 'info'); }
    }));
    const prCommentPanel = document.getElementById('prCommentPanel');
    const prCommentBody = document.getElementById('prCommentBody');
    const prCommentFb = document.getElementById('prCommentFeedback');
    inspRoot?.querySelectorAll('[data-pr-action="comment-toggle"]').forEach(btn => btn.addEventListener('click', () => {
      if (!prCommentPanel) return;
      prCommentPanel.hidden = !prCommentPanel.hidden;
      if (!prCommentPanel.hidden) {
        if (prCommentFb) { prCommentFb.textContent = ''; prCommentFb.hidden = true; prCommentFb.style.color = ''; }
        prCommentBody?.focus();
      }
    }));
    document.getElementById('btnPrCommentCancel')?.addEventListener('click', () => {
      if (prCommentPanel) prCommentPanel.hidden = true;
    });
    document.getElementById('btnPrCommentSubmit')?.addEventListener('click', async () => {
      const submitBtn = document.getElementById('btnPrCommentSubmit');
      const txt = String((prCommentBody && prCommentBody.value) || '').trim();
      if (!txt) {
        if (prCommentFb) { prCommentFb.textContent = '남길 의견을 입력해 주세요.'; prCommentFb.style.color = 'var(--red)'; prCommentFb.hidden = false; }
        prCommentBody?.focus();
        return;
      }
      if (submitBtn) submitBtn.disabled = true;
      if (prCommentFb) { prCommentFb.textContent = ''; prCommentFb.hidden = true; }
      try {
        await api(`/api/tasks/${encodeURIComponent(item.id)}/comments`, {
          method: 'POST',
          body: JSON.stringify({
            author: state.currentUser || '대표',
            body: txt,
            entry_kind: 'comment',
            evidence_ref: item.pr_number ? `PR #${item.pr_number}` : (item.branch || item.id)
          })
        });
        if (prCommentBody) prCommentBody.value = '';
        if (prCommentFb) {
          prCommentFb.textContent = '의견을 남겼어요. 병합은 GitHub에서 진행해 주세요.';
          prCommentFb.style.color = 'var(--emerald-dark)';
          prCommentFb.hidden = false;
        }
        toast('의견을 남겼어요. 병합은 GitHub에서 진행해 주세요.', 'ok');
      } catch (err) {
        const msg = String(err?.message || '의견을 남기지 못했어요.');
        if (prCommentFb) { prCommentFb.textContent = msg; prCommentFb.style.color = 'var(--red)'; prCommentFb.hidden = false; }
        toast(msg, 'err');
      } finally {
        if (submitBtn && submitBtn.isConnected) submitBtn.disabled = false;
      }
    });
    inspRoot?.querySelectorAll('.uxi-sha[data-copy-text]').forEach(b => b.addEventListener('click', async e => {
      e.preventDefault();
      e.stopPropagation();
      const txt = b.dataset.copyText || '';
      try { await navigator.clipboard.writeText(txt); toast(`SHA 복사됨: ${txt}`, 'ok'); }
      catch { toast(txt, 'info'); }
    }));

    await loadPagedAuditLog({
      taskId: item.id,
      boxId: 'infAuditBox',
      slotId: 'infAuditMoreSlot',
      emptyText: '로그 없음',
      renderRow: a => `<div class="term-line"><span style="color:#94a3b8">${fmtDate(a.at)}</span><span style="color:#38bdf8">${esc(a.actor)}</span><span>${esc(a.event)}</span></div>`
    });
  }

  async function loadPagedAuditLog({ taskId, boxId, slotId, emptyText, renderRow }) {
    let entries = [];
    let offset = 0;
    let total = 0;
    let hasMore = false;
    let loadingMore = false;
    let errMsg = '';
    const renderSlot = () => {
      const slot = document.getElementById(slotId);
      if (!slot) return;
      slot.innerHTML = buildHistoryMoreBarHtml({
        offset: hasMore ? offset : 0,
        loading: loadingMore,
        errMsg,
        barId: `${slotId}Bar`
      });
      slot.querySelector('[data-history-more]')?.addEventListener('click', loadOlder);
    };
    const renderBox = (preserveTopPrepend) => {
      const box = document.getElementById(boxId);
      if (!box) return;
      const prevHeight = preserveTopPrepend ? box.scrollHeight : 0;
      const prevTop = preserveTopPrepend ? box.scrollTop : 0;
      box.removeAttribute('aria-busy');
      box.innerHTML = entries.length ? entries.map(renderRow).join('') : emptyText;
      if (preserveTopPrepend) {
        box.scrollTop = prevTop + (box.scrollHeight - prevHeight);
      }
    };
    const loadOlder = async () => {
      if (loadingMore || !hasMore || offset <= 0) return;
      const startBox = document.getElementById(boxId);
      const { prevOffset, prevLimit } = calcPrevHistoryPage(offset);
      loadingMore = true;
      errMsg = '';
      renderSlot();
      try {
        const r = await api(`/api/tasks/${encodeURIComponent(taskId)}/audit?offset=${prevOffset}&limit=${prevLimit}`);
        const page = parsePagedHistoryResponse(r, 'audit');
        entries = dedupeInspHistoryEntries(prependUniqueHistory(page.items, entries, 'audit'), 'audit');
        total = Math.max(total, page.total);
        offset = page.hasMore ? Math.min(prevOffset, page.offset) : 0;
        hasMore = offset > 0;
        loadingMore = false;
        const curBox = document.getElementById(boxId);
        if (curBox && curBox === startBox && curBox.isConnected) {
          renderSlot();
          renderBox(true);
        }
      } catch (err) {
        loadingMore = false;
        errMsg = String(err?.message || '이전 기록을 불러오지 못했습니다.');
        const curBox = document.getElementById(boxId);
        if (curBox && curBox === startBox && curBox.isConnected) renderSlot();
      }
    };
    try {
      const r = await api(`/api/tasks/${encodeURIComponent(taskId)}/audit`);
      const page = parsePagedHistoryResponse(r, 'audit');
      entries = dedupeInspHistoryEntries(prependUniqueHistory(page.items, [], 'audit'), 'audit');
      total = page.total;
      offset = page.offset;
      hasMore = page.hasMore;
      renderSlot();
      renderBox(false);
    } catch {
      const box = document.getElementById(boxId);
      if (box) {
        box.removeAttribute('aria-busy');
        box.textContent = '감사 로그를 불러올 수 없습니다.';
      }
    }
  }

  function openAreaInspector(a, opts = {}) {
    // ---- v0.2.8: 통일된 상단 요약 (남은 할일 · 하는 중 · 열린 PR · 담당) ----
    const rfApproved = Boolean(a.approved_by);
    const rejectedAreasMap = (typeof loadRejectedAreasLocal === 'function')
      ? loadRejectedAreasLocal()
      : ((typeof hmGetRejectedAreasMap === 'function') ? hmGetRejectedAreasMap() : {});
    const rawRejection = (typeof hmGetAreaRejection === 'function')
      ? hmGetAreaRejection(a, rejectedAreasMap)
      : ((a && (a.rejected_at || a.rejected_by))
        ? { reason: String(a.rejected_reason || '').trim(), at: a.rejected_at ?? null, by: a.rejected_by ?? null, source: 'server' }
        : (rejectedAreasMap && rejectedAreasMap[a.area_id] ? rejectedAreasMap[a.area_id] : null));
    const rejectedAreaInfo = !rfApproved ? rawRejection : null;
    const rfAreaTasks = (state.tasks || []).filter(t => t.area_id === a.area_id);
    const activeTasks = inspSortTasksByUrgency(
      rfAreaTasks.filter(t => !isTaskProgressDoneStatus(t.status) && t.status !== 'cancelled')
    );
    const doingAreaTasks = rfAreaTasks.filter(t => typeof tasksIsDoing === 'function'
      ? tasksIsDoing(t)
      : (t && (t.status === 'running' || t.status === 'dispatched' || t.status === 'accepted')));
    const openPrSeen = new Set();
    const openPrItems = [];
    const pushOpenPr = (taskId, prNum, title) => {
      const key = prNum ? `pr:${prNum}` : `id:${taskId}`;
      if (!taskId || openPrSeen.has(key)) return;
      openPrSeen.add(key);
      openPrItems.push({ taskId, prNum, title: title || 'PR' });
    };
    ((state.inflight && Array.isArray(state.inflight.sections)) ? state.inflight.sections : []).forEach(sec => {
      if (sec.key === 'landed') return;
      (Array.isArray(sec.items) ? sec.items : []).forEach(it => {
        if (!it || it.status === 'merged' || it.section === 'landed') return;
        if (it.area_id === a.area_id || (a.name && it.area_name === a.name)) {
          pushOpenPr(it.id || it.task_id, it.pr_number, it.title);
        }
      });
    });
    rfAreaTasks.forEach(t => {
      if (t.pr_number && !isTaskProgressDoneStatus(t.status) && t.status !== 'cancelled') {
        pushOpenPr(t.task_id, t.pr_number, t.title);
      }
    });
    const rfOwner = uxiAreaOwnerLabel(a);
    const ownerDev = a.owner_host_id || a.owner_host
      ? (state.devices || []).find(d => d && (d.host_id === a.owner_host_id || d.host_id === a.owner_host || d.display_name === a.owner_host))
      : null;
    const ownerHtml = ownerDev
      ? inspRefBtnHtml('device', ownerDev.host_id, ownerDev.display_name || rfOwner, { inline: true })
      : (rfOwner && rfOwner !== '-' ? esc(rfOwner) : '');
    const areaThreads = inspFindLinkedThreads({ areaId: a.area_id, areaName: a.name });
    const rfDiverge = uxiDivergeText(a, 'main');
    const rfSummaryHtml = `
      <div class="insp-sec mob-insp-readfirst">
        <h4>핵심 요약 ${inspIdCopyBarHtml(a.area_id)}</h4>
        <div class="mob-rf-grid">
          ${mobReadFirstCell('승인', `<span class="badge ${rfApproved ? 'ok' : 'warn'}">${rfApproved ? '✓ 승인됨' : '승인 대기'}</span>`)}
          ${ownerHtml ? mobReadFirstCell('담당', ownerHtml) : ''}
          ${a.merge_order ? mobReadFirstCell('머지 순서', `#${esc(a.merge_order)}`) : ''}
          ${a.branch ? mobReadFirstCell('브랜치', `<span class="mono">${esc(a.branch)}</span>`) : ''}
          ${rfDiverge ? mobReadFirstCell('앞섬/뒤처짐', `<span class="badge">${esc(rfDiverge)}</span>`) : ''}
          ${mobReadFirstCell('남은 할일', `<span class="badge tabular-nums">${activeTasks.length}건</span>`)}
          ${mobReadFirstCell('하는 중', `<span class="badge tabular-nums">${doingAreaTasks.length}건</span>`)}
          ${openPrItems.length ? mobReadFirstCell('열린 PR', `<span class="badge cyan">${openPrItems.length}건</span>`) : ''}
          ${a.drift_count ? mobReadFirstCell('커밋 늦음', `<span class="badge danger">${esc(a.drift_count)}</span>`) : ''}
        </div>
        ${activeTasks.length ? `
          <div class="insp-summary-group">
            <div class="insp-summary-label">남은 할일 (${activeTasks.length})</div>
            <div class="insp-ref-list">${activeTasks.map(t => inspTaskRowHtml(t, { showAssignee: true })).join('')}</div>
          </div>` : ''}
        ${openPrItems.length ? `
          <div class="insp-summary-group">
            <div class="insp-summary-label">열린 PR (${openPrItems.length})</div>
            <div class="insp-ref-list">${openPrItems.map(p => `<div class="insp-ref-row"><div class="insp-ref-row-main"><button type="button" class="insp-ref-row-title" data-ref="${esc(`pr:${p.taskId}`)}" title="${esc(p.title)} 열기">${p.prNum ? `#${esc(p.prNum)} · ` : ''}${esc(p.title)}</button></div></div>`).join('')}</div>
          </div>` : ''}
        ${areaThreads.length ? `
          <div class="insp-summary-group">
            <div class="insp-summary-label">연결된 결정 (${areaThreads.length})</div>
            <div class="insp-ref-list">${areaThreads.map(th => `<div class="insp-ref-row"><div class="insp-ref-row-main"><button type="button" class="insp-ref-row-title" data-ref="${esc(`decision:${th.thread_id}`)}">${esc(th.title)}</button></div><div class="insp-ref-row-meta"><span class="badge ${th.status === 'needs_human' ? 'warn' : (th.status === 'resolved' ? 'ok' : '')}">${esc(inspThreadStatusKo(th.status))}</span></div></div>`).join('')}</div>
          </div>` : ''}
      </div>
      ${mobInspJumpChipsHtml([
        activeTasks.length ? { listKind: 'task', filter: encodeRefFilter({ area: a.area_id, ...(a.project_id ? { project: a.project_id } : {}) }), label: '할일 보드', title: '할일 보드에서 이 영역 할일 보기' } : null,
        openPrItems.length ? { listKind: 'pr', filter: a.project_id ? `project=${a.project_id}` : '', label: '열린 PR', title: 'PR 모두 보기 화면 열기' } : null,
        { listKind: 'area', filter: a.project_id ? `project=${a.project_id}` : '', label: '영역 모두 보기', title: '영역 맵·권한 보드·Git 그래프 열기' },
        areaThreads[0] ? { refKind: 'decision', id: areaThreads[0].thread_id, label: '결정 열기', title: '연결된 결정·논의 열기' } : null,
      ])}
    `;
    const areaActRowHtml = `
      <div class="insp-sec">
        ${rejectedAreaInfo ? `<div class="insp-reason-note" role="note" style="margin:0 0 8px">받지 않기로 한 영역이에요${rejectedAreaInfo.reason ? ` — ${esc(rejectedAreaInfo.reason)}` : ''}</div>` : ''}
        <div class="insp-area-actions" style="display:flex;gap:6px;flex-wrap:wrap">
          ${!rfApproved ? `<button type="button" class="btn sm emerald" id="btnInspApproveArea">승인하기</button>` : ''}
          ${!rfApproved && !rejectedAreaInfo ? `<button type="button" class="btn sm danger-outline" id="btnInspRejectAreaToggle">안 할래요</button>` : ''}
          ${!rfApproved && rejectedAreaInfo ? `<button type="button" class="btn sm" id="btnInspRestoreAreaProposal">다시 승인 후보에 올리기</button>` : ''}
          <button type="button" class="btn sm${(a.drift_count || 0) > 0 ? ' danger-outline' : ''}" id="btnInspRebaseArea">리베이스${(a.drift_count || 0) > 0 ? ` (${esc(a.drift_count)})` : ''}</button>
        </div>
        ${!rfApproved && !rejectedAreaInfo ? `<div id="inspRejectAreaBox" hidden style="margin-top:8px">
          <div style="display:flex;gap:6px;flex-wrap:wrap;align-items:center">
            <input type="text" id="inspRejectAreaInput" class="f-input" maxlength="300" placeholder="안 할래요 이유를 적어 주세요 (선택)" aria-label="영역 안 할래요 이유 (선택)" style="flex:1;min-width:160px">
            <button type="button" class="btn sm danger" id="btnInspRejectAreaSubmit">안 할래요 확정</button>
          </div>
        </div>` : ''}
      </div>`;
    // ---- UXI-R05 (#57): 브랜치 커밋 이력 (최대 10건 · SHA 복사 · GitHub 링크) ----
    const inspCommits = uxiAreaCommits(a).slice(0, 10);
    const uxiBranchCommitsHtml = list => list.length
      ? list.map(uxiCommitDetailRowHtml).join('')
      : '<div class="muted" style="font-size:12px">아직 커밋 없음 — 브랜치 동기화 또는 작업 시작 대기</div>';
    const violCnt = Number(a.area_violation || 0);
    const uxiViolHtml = violCnt > 0 ? `
      <div class="insp-sec">
        <h4>영역 경계 위반</h4>
        <div class="uxi-violation-box">
          <span class="badge danger">${f4Icon('warn', 12)} 위반 ${violCnt}건 감지</span>
          <div class="uxi-violation-file">승인된 글롭 외 파일 수정이 감지되었습니다. 연결된 <code>PR</code>·위반 스레드에서 상세 파일과 사유를 확인하세요.</div>
          <button type="button" class="btn sm danger-outline" id="btnUxiViolJump">위반 스레드·PR 확인 ↗</button>
        </div>
      </div>` : '';
    setInspector('영역', a.name, `${rfSummaryHtml}
      ${areaActRowHtml}
      ${uxiViolHtml}
      <div class="insp-sec">
        <h4>브랜치 커밋 이력 <span class="badge">${inspCommits.length}건</span></h4>
        <div class="uxi-branch-commits" id="uxiBranchCommits">${uxiBranchCommitsHtml(inspCommits)}</div>
      </div>
      <div class="insp-sec">
        <details class="mob-edit-disclosure"${!rfApproved ? ' open' : ''}>
          <summary class="mob-edit-summary">영역 경계 정보 <span class="mob-edit-chev" aria-hidden="true">▾</span></summary>
          <div class="mob-edit-body">
            ${ownerHtml ? `<div style="font-size:11.5px"><b>담당 컴퓨터:</b> ${ownerHtml}</div>` : ''}
            <div style="font-size:11.5px"><b>승인자:</b> ${esc(a.approved_by || '미승인')}</div>
            <div style="font:500 11px var(--mono);background:var(--surface);padding:6px;border-radius:6px;border:1px solid var(--border)">${esc(parseList(a.scope_globs).join('\n'))}</div>
          </div>
        </details>
      </div>
    `, { type: 'area', id: a.area_id, title: a.name, data: a });
    bindMobInspJumpChips();

    // SHA 복사 바인딩 (인스펙터 커밋 행)
    const bindUxiShaCopy = root => {
      root.querySelectorAll('.uxi-sha[data-copy-text]').forEach(b => b.addEventListener('click', async e => {
        e.preventDefault();
        e.stopPropagation();
        const txt = b.dataset.copyText || '';
        try { await navigator.clipboard.writeText(txt); toast(`SHA 복사됨: ${txt}`, 'ok'); }
        catch { toast(txt, 'info'); }
      }));
    };
    const commitsBox = document.getElementById('uxiBranchCommits');
    if (commitsBox) bindUxiShaCopy(commitsBox);
    // 최신 커밋 비동기 갱신 (GET /api/areas/<id>/commits)
    (async () => {
      try {
        const r = await api(`/api/areas/${encodeURIComponent(a.area_id)}/commits`);
        const fresh = (Array.isArray(r && r.commits) ? r.commits : []).filter(c => c && (c.sha || c.short_sha));
        const box = document.getElementById('uxiBranchCommits');
        if (box && fresh.length && (state.selected?.type === 'area' && state.selected?.id === a.area_id)) {
          box.innerHTML = uxiBranchCommitsHtml(fresh.slice(0, 10));
          bindUxiShaCopy(box);
        }
      } catch {}
    })();

    document.getElementById('btnUxiViolJump')?.addEventListener('click', async () => {
      const th = (state.threads || []).find(t => isAreaViolationThread(t)
        && (t.area_id === a.area_id || t.area_name === a.name || parseList(t.related_areas).some(r => r === a.area_id || r === a.name)));
      if (th) {
        state.activeThreadId = th.thread_id;
        await switchTab('threads');
        await openThreadInspector(th.thread_id);
      } else if (Number(a.open_pr_number || 0) > 0) {
        await openRef({ kind: 'pr', id: String(a.open_pr_number) });
      } else {
        toast('연결된 위반 스레드나 열린 PR이 없습니다.', 'info');
      }
    });

    document.getElementById('btnInspRebaseArea')?.addEventListener('click', async e => {
      const btn = e.currentTarget;
      btn.disabled = true;
      try {
        if (a.project_id && a.project_id !== activeProjectIdFallback()) {
          await api('/api/tasks', {
            method: 'POST',
            body: JSON.stringify({
              project_id: a.project_id,
              area_id: a.area_id,
              title: `[rebase] ${a.name} 브랜치 최신화`,
              priority: 'P1'
            })
          });
          toast('리베이스 할일이 생성되었습니다.', 'ok');
          await refreshAll();
        } else {
          await createRebaseTask(a.area_id, a.name);
        }
      } catch (err) {
        toast(err.message, 'err');
      } finally {
        btn.disabled = false;
      }
    });

    const approveAreaWithToast = async () => {
      await api(`/api/areas/${encodeURIComponent(a.area_id)}/approve`, { method: 'POST', body: JSON.stringify({ approved_by: 'human' }) });
      if (typeof clearRejectedAreaLocal === 'function') clearRejectedAreaLocal(a.area_id);
      const unassigned = (state.tasks || []).filter(t => t && t.area_id === a.area_id && !t.assignee_id && !t.assignee_person_id && t.status !== 'done' && t.status !== 'cancelled');
      if (unassigned.length > 0) {
        toast(`승인했어요 · 할일 담당자가 아직 없어요 (${unassigned.length}건)`, 'ok', {
          label: '맡기기',
          onClick: async () => { await openTaskInspector(unassigned[0], opts); }
        });
      } else {
        toast(`승인했어요 · '${a.name || '영역'}'에서 작업을 이어갈 수 있어요`, 'ok');
      }
      await refreshAll();
    };
    document.getElementById('btnInspApproveArea')?.addEventListener('click', approveAreaWithToast);
    if (!rfApproved && !rejectedAreaInfo) {
      setInspActionFooter({ kind: 'area_approval', label: '승인하기', onAction: approveAreaWithToast }, { type: 'area', id: a.area_id, data: a });
    } else {
      setInspActionFooter(null, { type: 'area', id: a.area_id, data: a });
    }
    document.getElementById('btnInspRejectAreaToggle')?.addEventListener('click', () => {
      const box = document.getElementById('inspRejectAreaBox');
      if (box) {
        box.hidden = !box.hidden;
        if (!box.hidden) document.getElementById('inspRejectAreaInput')?.focus();
      }
    });
    document.getElementById('inspRejectAreaInput')?.addEventListener('keydown', ev => {
      const ime = (typeof isImeComposing === 'function') ? isImeComposing(ev) : Boolean(ev && (ev.isComposing || ev.keyCode === 229 || ev.which === 229));
      if (ime) return;
      if (ev.key === 'Enter') {
        ev.preventDefault();
        document.getElementById('btnInspRejectAreaSubmit')?.click();
      } else if (ev.key === 'Escape') {
        ev.preventDefault();
        const box = document.getElementById('inspRejectAreaBox');
        if (box) box.hidden = true;
      }
    });
    document.getElementById('btnInspRejectAreaSubmit')?.addEventListener('click', async () => {
      const reason = String(document.getElementById('inspRejectAreaInput')?.value || '').trim();
      try {
        if (typeof rejectAreaProposal === 'function') {
          await rejectAreaProposal(a.area_id, reason, a.name);
        } else {
          toast(`${a.name || '새 영역'}을(를) 받지 않기로 했어요.`, 'ok');
        }
        const latest = (state.areas || []).find(x => x && x.area_id === a.area_id) || a;
        openAreaInspector(latest, opts);
      } catch (err) {
        toast((err && err.message) || '처리에 실패했어요.', 'err');
      }
    });
    document.getElementById('btnInspRestoreAreaProposal')?.addEventListener('click', async () => {
      try {
        if (typeof restoreAreaProposal === 'function') {
          await restoreAreaProposal(a.area_id, a.name);
        } else {
          if (typeof clearRejectedAreaLocal === 'function') clearRejectedAreaLocal(a.area_id);
          toast(`${a.name || '새 영역'}을(를) 다시 승인 후보에 올렸어요.`, 'ok');
          await refreshAll();
        }
        const latest = (state.areas || []).find(x => x && x.area_id === a.area_id) || a;
        openAreaInspector(latest, opts);
      } catch (err) {
        toast((err && err.message) || '처리에 실패했어요.', 'err');
      }
    });
  }

  async function openThreadInspector(threadId) {
    try {
      const d = await api(`/api/threads/${encodeURIComponent(threadId)}`);
      const t = d.thread || d;
      const comments = dedupeInspHistoryEntries(d.comments || [], 'comment');
      const inRoomMode = state.tab === 'threads' && state.threadViewMode === 'room' && !isMobileViewport();
      const linkedTaskIds = new Set();
      if (t.task_id) linkedTaskIds.add(String(t.task_id).trim());
      parseList(t.related_tasks).forEach(x => { const s = String(x || '').trim(); if (s) linkedTaskIds.add(s); });
      const linkedTasks = inspSortTasksByUrgency(
        Array.from(linkedTaskIds).map(id => (state.tasks || []).find(x => x && x.task_id === id)).filter(Boolean)
      );
      const allMs = inspFindAllMilestones();
      const linkedMsIds = new Set();
      if (t.milestone_id) linkedMsIds.add(String(t.milestone_id).trim());
      linkedTasks.forEach(tk => { if (tk.milestone_id) linkedMsIds.add(String(tk.milestone_id).trim()); });
      const linkedMilestones = Array.from(linkedMsIds).map(id => allMs.find(m => m && m.milestone_id === id)).filter(Boolean);
      const linkedArea = (state.areas || []).find(x => x.area_id === t.area_id || (t.area_name && x.name === t.area_name));
      const linkedTask = linkedTasks[0] || null;
      const prof = (typeof threadDecisionProfile === 'function')
        ? threadDecisionProfile(t, linkedTask)
        : { question: String(t.decision_question || t.title || '').trim(), summary: String(t.context_summary || t.description || '').trim(), options: [] };
      const isUnresolved = t.status !== 'resolved' && t.status !== 'closed';
      const decisionOptsHtml = (typeof renderDecisionOptionsHtml === 'function')
        ? renderDecisionOptionsHtml(prof, 'inspDecOpt')
        : '';
      const decisionTopHtml = isUnresolved ? `
        <div class="insp-sec insp-decision-top">
          <div class="db-q-label">질문</div>
          <div class="db-question">${esc(prof.question || t.title)}</div>
          ${prof.summary ? `<div class="db-section-label" style="margin-top:6px">상황</div><div class="db-body">${esc(truncText(prof.summary, 320))}</div>` : ''}
          ${decisionOptsHtml}
          ${!decisionOptsHtml ? `<div class="f-group" style="margin-top:6px"><label for="inspDecFreeText" class="db-section-label">결정 내용</label><textarea id="inspDecFreeText" rows="2" placeholder="결정 내용을 입력하세요..."></textarea></div>` : ''}
          <label style="font-size:11px;display:flex;align-items:center;gap:5px;margin-top:6px"><input type="checkbox" id="inspDecFollowupChk"> 후속 할일 함께 만들기</label>
          <div style="display:flex;gap:6px;margin-top:8px;flex-wrap:wrap">
            <button type="button" class="btn sm primary" id="btnInspDecConfirm" style="flex:1;min-height:44px">${prof.options && prof.options.length ? '선택한 안으로 확정' : '확정'}</button>
          </div>
          <div id="inspDecFeedback" class="pt-inline-err" role="status" aria-live="polite" hidden></div>
          <button type="button" class="btn sm ghost" id="btnInspOpenRoom" style="width:100%;min-height:44px;margin-top:6px">대화 열기</button>
        </div>` : `
        <div class="insp-sec">
          <button type="button" class="btn sm ghost" id="btnInspOpenRoom" style="width:100%;min-height:44px">대화 열기</button>
        </div>`;
      const summaryHtml = `
        <div class="insp-sec mob-insp-readfirst">
          <h4>핵심 요약 ${inspIdCopyBarHtml(t.thread_id)}</h4>
          <div class="mob-rf-grid">
            ${t.status ? mobReadFirstCell('상태', `<span class="badge ${t.status === 'needs_human' ? 'warn' : (t.status === 'resolved' ? 'ok' : '')}">${esc(inspThreadStatusKo(t.status))}</span>`) : ''}
            ${mobReadFirstCell('메시지', `${comments.length}건`)}
            ${(t.updated_at || t.created_at) ? mobReadFirstCell('최근 갱신', esc(fmtTimeAgo(t.updated_at || t.created_at))) : ''}
            ${linkedArea ? mobReadFirstCell('영역', inspRefBtnHtml('area', linkedArea.area_id, linkedArea.name, { inline: true })) : ''}
          </div>
          <div style="display:flex;gap:5px;flex-wrap:wrap">${impactBadgesHtml(t)}</div>
          ${linkedTasks.length ? `
            <div class="insp-summary-group">
              <div class="insp-summary-label">관련 할일 (${linkedTasks.length})</div>
              <div class="insp-ref-list">${linkedTasks.map(tk => inspTaskRowHtml(tk, { showAssignee: true })).join('')}</div>
            </div>` : ''}
          ${linkedMilestones.length ? `
            <div class="insp-summary-group">
              <div class="insp-summary-label">목표 (${linkedMilestones.length})</div>
              <div class="insp-summary-chips">${linkedMilestones.map(m => inspRefBtnHtml('milestone', m.milestone_id, m.title)).join('')}</div>
            </div>` : ''}
        </div>
        ${t.resolution ? `<div class="insp-sec"><h4>확정된 결론</h4><div style="font-size:12px;line-height:1.5">${esc(t.resolution)}</div></div>` : ''}`;
      const roomContextHtml = `
        ${decisionTopHtml}
        ${summaryHtml}
        <div class="muted" style="font-size:11.5px;padding:0 2px">위에서 바로 고르고 확정하거나, 대화 열기에서 이어서 논의할 수 있습니다.</div>`;
      const fullThreadHtml = `
        ${decisionTopHtml}
        ${summaryHtml}
        <div class="insp-sec">
          <h4>논의 스레드 (${comments.length})</h4>
          ${comments.length ? comments.map(c => `
            <div style="background:var(--surface);border:1px solid var(--border);border-radius:8px;padding:7px 9px">
              <div style="display:flex;justify-content:space-between;align-items:center;gap:6px;font:600 10px var(--mono);color:var(--muted)">
                <span style="display:inline-flex;align-items:center;gap:6px">${esc(resolvePeerDisplayName(c.author || '-'))}${renderCommentDeliveryStatus(c.delivery_status)}</span><span>${fmtTimeAgo(c.created_at)}</span>
              </div>
              <div style="font-size:11.5px;margin-top:3px">${esc(c.body)}</div>
            </div>
          `).join('') : '<div class="muted" style="font-size:11px">코멘트가 없습니다.</div>'}
        </div>`;
      setInspector(inRoomMode ? '연관 근거' : '결정', t.title, inRoomMode ? roomContextHtml : fullThreadHtml, { type: 'thread', id: t.thread_id, title: t.title, data: t });
      bindMobInspJumpChips();
      if (isUnresolved && (t.status === 'needs_human' || (prof.options && prof.options.length > 0))) {
        setInspActionFooter({
          kind: 'decision',
          label: (prof.options && prof.options.length > 0) ? '선택한 안으로 확정' : '확정하기',
          onAction: () => { document.getElementById('btnInspDecConfirm')?.click(); }
        }, { type: 'thread', id: t.thread_id, data: t });
      } else {
        setInspActionFooter(null, { type: 'thread', id: t.thread_id, data: t });
      }

      document.getElementById('btnInspOpenRoom')?.addEventListener('click', async () => {
        state.activeThreadId = t.thread_id;
        state.threadViewMode = 'room';
        state.mobRoomPane = 'detail';
        if (isMobileViewport() && typeof closeMobInspectorSheet === 'function') closeMobInspectorSheet();
        await switchTab('threads');
      });

      document.getElementById('btnInspDecConfirm')?.addEventListener('click', async e => {
        const confirmBtn = e.currentTarget;
        const fbEl = document.getElementById('inspDecFeedback');
        const selectedOpt = document.querySelector('#inspBody input[name="inspDecOpt"]:checked');
        const freeText = String(document.getElementById('inspDecFreeText')?.value || '').trim();
        const followup = Boolean(document.getElementById('inspDecFollowupChk')?.checked);
        let payload;
        if (selectedOpt) {
          payload = {
            selected_option_id: selectedOpt.value,
            selected_option_label: selectedOpt.dataset.optLabel || '',
            resolution: `[선택 확정] ${selectedOpt.dataset.optLabel || selectedOpt.value}`,
            decided_by: 'human',
            create_followup_task: followup,
            followup_title: `[후속] ${t.title}`,
            followup_area_id: t.area_id
          };
        } else if (freeText) {
          payload = {
            resolution: freeText,
            decided_by: 'human',
            create_followup_task: followup,
            followup_title: `[후속] ${t.title}`,
            followup_area_id: t.area_id
          };
        } else {
          if (fbEl) {
            fbEl.textContent = '선택지를 고르거나 결정 내용을 입력해 주세요.';
            fbEl.hidden = false;
          }
          document.getElementById('inspDecFreeText')?.focus();
          return;
        }
        confirmBtn.disabled = true;
        try {
          const prevStatus = t.status || 'needs_human';
          const prevWaitingOn = t.waiting_on || 'human';
          const prevResolution = t.resolution || null;
          await api(`/api/threads/${encodeURIComponent(t.thread_id)}/resolve`, {
            method: 'POST',
            body: JSON.stringify(payload)
          });
          const relCnt = linkedTasks.length;
          const msg = relCnt > 0
            ? `결정을 확정했어요 · 관련 할일 ${relCnt}건에 반영`
            : (selectedOpt ? `결정을 확정했어요 · '${truncText(selectedOpt.dataset.optLabel || selectedOpt.value, 20)}' 선택` : '결정을 확정했어요');
          toast(msg, 'ok', {
            label: '되돌리기',
            onClick: async () => {
              try {
                await api(`/api/threads/${encodeURIComponent(t.thread_id)}`, {
                  method: 'PATCH',
                  body: JSON.stringify({ status: prevStatus, waiting_on: prevWaitingOn, resolution: prevResolution })
                });
                toast('결정을 다시 열었어요.', 'info');
                await refreshAll();
                await openThreadInspector(t.thread_id);
              } catch (e2) { toast(String((e2 && e2.message) || '되돌리지 못했어요.'), 'err'); }
            }
          });
          await refreshAll();
          await openThreadInspector(t.thread_id);
        } catch (err) {
          if (fbEl) {
            fbEl.textContent = String(err?.message || '확정에 실패했습니다.');
            fbEl.hidden = false;
          }
          toast(err.message || '확정에 실패했습니다.', 'err');
          confirmBtn.disabled = false;
        }
      });
    } catch (err) { toast(err.message, 'err'); }
  }

  function openDeviceInspector(d, opts = {}) {
    const members = Array.isArray(d.members) ? d.members : [];
    const firstPeer = members[0]?.peer_id || '';
    const baseUrl = API_BASE || location.origin;
    const uninstUrl = os => `${API_BASE}/api/devices/uninstaller?os=${os}&host_id=${encodeURIComponent(d.host_id)}&teamd_url=${encodeURIComponent(baseUrl)}`;
    const statusLabel = isDeviceRevoked(d) ? '<span class="badge danger">해지됨</span>' : '<span class="badge ok">등록됨</span>';
    const dp = ptDevicePresenceDisplay(d);
    const presenceBadge = `<span class="badge ${dp.cls}">${esc(dp.lbl)}</span>`;
    const lastSeenText = dp.presence === 'never' ? '신호 없음' : fmtTimeAgo(d.last_seen_at);
    const ownerPid = String(d.person_id || d.owner_person_id || members.find(m => m && m.person_id)?.person_id || '').trim();
    const ownerPerson = ownerPid ? inspFindPerson(ownerPid) : null;
    const assignedTasks = getDeviceAssignedTasks(d);
    const activeAssignedTasks = getActiveDeviceTasks(d);
    const notStartedCnt = assignedTasks.filter(t => t.status === 'queued' || t.status === 'assigned').length;
    const isSilentOrOffline = Boolean(dp.quiet);
    const handoffCount = activeAssignedTasks.length;
    const onlineAgents = getOnlineReassignAgents(state.projectId, { excludeHostId: d.host_id });
    const bulkHandoffHtml = handoffCount > 0 ? `
      <div class="insp-sec" id="devBulkHandoffSec">
        <button type="button" class="btn sm ${isSilentOrOffline ? 'danger' : 'primary'}" id="btnDevBulkHandoffToggle" style="width:100%;min-height:44px;justify-content:center" aria-expanded="${opts.openHandoff ? 'true' : 'false'}">맡은 할일 ${handoffCount}개 모두 넘기기</button>
        <div id="devBulkHandoffPanel" ${opts.openHandoff ? '' : 'hidden'} style="margin-top:8px;display:flex;flex-direction:column;gap:6px">
          <label for="devBulkHandoffSel" class="muted" style="font-size:11.5px">누구에게 넘길까요?${onlineAgents.length === 0 ? ' (신호 있는 다른 컴퓨터가 없어 사람 또는 담당 비우기만 고를 수 있어요)' : ''}</label>
          <select id="devBulkHandoffSel" aria-label="넘길 대상 선택" style="min-height:44px">${buildReassignTargetOptionsHtml(state.projectId, '', { excludeHostId: d.host_id, blankLabel: '아무나 (담당 비우기)' })}</select>
          <div style="display:flex;gap:6px">
            <button type="button" class="btn sm ${isSilentOrOffline ? 'danger' : 'primary'}" id="btnDevBulkHandoffConfirm" style="flex:1;min-height:44px">넘기기 확정 (${handoffCount}개)</button>
            <button type="button" class="btn sm ghost" id="btnDevBulkHandoffCancel" style="min-height:44px">취소</button>
          </div>
          <div id="devBulkHandoffStatus" class="pt-inline-err" role="status" aria-live="polite" hidden></div>
        </div>
      </div>` : '';
    const rfSummaryHtml = `
      <div class="insp-sec mob-insp-readfirst">
        <h4>핵심 요약 ${inspIdCopyBarHtml(d.host_id)}</h4>
        <div class="mob-rf-grid">
          ${mobReadFirstCell('등록 상태', statusLabel)}
          ${mobReadFirstCell('신호 상태', presenceBadge)}
          ${mobReadFirstCell('마지막 신호', esc(lastSeenText))}
          ${ownerPerson ? mobReadFirstCell('주인', inspRefBtnHtml('person', ownerPerson.person_id || ownerPid, ownerPerson.display_name || ownerPerson.name || '주인', { inline: true })) : ''}
          ${members.length ? mobReadFirstCell('에이전트', `<span class="badge tabular-nums">${members.length}개</span>`) : ''}
        </div>
        ${members.length ? `
          <div class="insp-summary-group">
            <div class="insp-summary-label">에이전트 (${members.length})</div>
            <div class="insp-summary-chips">${members.map(m => `<span class="badge tabular-nums" title="${esc(humanRoleLabel(m.role || 'coder'))}">${esc(m.display_name && !/^mcp-/i.test(m.display_name) ? m.display_name : humanRoleLabel(m.role || 'coder'))} · ${Number(m.active_tasks || 0)}/${Number(m.capacity || 1)}</span>`).join('')}</div>
          </div>` : ''}
        <div class="insp-summary-group">
          <div class="insp-summary-label tabular-nums">맡은 할일 전부 (${assignedTasks.length}건${notStartedCnt ? ` · 시작 전 ${notStartedCnt}건` : ''})</div>
          ${assignedTasks.length
            ? `<div class="insp-ref-list">${assignedTasks.map(t => inspTaskRowHtml(t, { showDue: true })).join('')}</div>`
            : '<div class="insp-empty-hint">맡은 할일이 없습니다.</div>'}
        </div>
      </div>
      ${bulkHandoffHtml}
      ${mobInspJumpChipsHtml([
        ownerPerson ? { refKind: 'person', id: ownerPerson.person_id || ownerPid, label: '주인', title: '주인 정보 열기' } : null,
        { listKind: 'task', filter: encodeRefFilter({ assignee: `host:${d.host_id}`, ...(state.projectId ? { project: state.projectId } : {}) }), label: '할일 보드', title: '할일 보드에서 이 컴퓨터 할일 보기' },
      ])}
    `;

    setInspector('컴퓨터', d.display_name || '컴퓨터', `${rfSummaryHtml}
      <div class="insp-sec">
        <details class="mob-edit-disclosure"${opts.openUnreg ? ' open' : ''}>
          <summary class="mob-edit-summary">관리 · 주소 · 토큰 · 해지 <span class="mob-edit-chev" aria-hidden="true">▾</span></summary>
          <div class="mob-edit-body">
            ${d.tailscale_ip ? `<div style="font-size:11.5px;margin-bottom:6px"><b>Tailscale IP:</b> <span class="mono">${esc(d.tailscale_ip)}</span></div>` : ''}
            <div style="display:flex;gap:6px;flex-wrap:wrap">
              <button class="btn sm" id="btnInspRotateTok">토큰 재발급</button>
              <button class="btn sm danger-outline" id="btnInspUnregister">컴퓨터 등록 해지</button>
            </div>
            <div class="unreg-box" id="inspUnregBox" ${opts.openUnreg ? '' : 'hidden'}>
              <div style="font-size:11px;color:var(--red);line-height:1.45">
                즉시 Bearer 토큰이 폐기되어 원격 리포터 연결이 차단되고 대시보드에서 해지됩니다.
              </div>
              <label style="display:flex;align-items:center;gap:6px;font-size:11px;cursor:pointer">
                <input type="checkbox" id="chkInspPurge" checked>
                <span>목록에서 완전히 삭제</span>
              </label>
              <div style="display:flex;gap:6px">
                <button class="btn sm danger" id="btnInspUnregConfirm">등록 해지 실행</button>
                <button class="btn sm" id="btnInspUnregCancel">취소</button>
              </div>
              <div class="unreg-links">
                <span class="muted" style="font-size:10px;width:100%">원격 서비스 제거 파일 내려받기:</span>
                <a class="unreg-link" href="${esc(uninstUrl('macos'))}" download>macOS .sh</a>
                <a class="unreg-link" href="${esc(uninstUrl('linux'))}" download>Linux .sh</a>
                <a class="unreg-link" href="${esc(uninstUrl('windows'))}" download>Windows .ps1</a>
              </div>
            </div>
          </div>
        </details>
      </div>
      <div class="insp-sec">
        <details class="mob-edit-disclosure">
          <summary class="mob-edit-summary">주고받은 메시지 <span class="mob-edit-chev" aria-hidden="true">▾</span></summary>
          <div class="mob-edit-body">
            ${renderBridgeInspectorSection(firstPeer, '')}
          </div>
        </details>
      </div>
    `, { type: 'device', id: d.host_id, title: d.display_name, data: d });
    bindMobInspJumpChips();
    if (isSilentOrOffline && handoffCount > 0) {
      setInspActionFooter({
        kind: 'reassign',
        label: '다시 맡기기',
        tone: 'danger',
        onAction: () => {
          const toggle = document.getElementById('btnDevBulkHandoffToggle');
          const panel = document.getElementById('devBulkHandoffPanel');
          if (panel && panel.hidden && toggle) toggle.click();
          document.getElementById('devBulkHandoffSel')?.focus();
        }
      }, { type: 'device', id: d.host_id, data: d });
    } else {
      setInspActionFooter(null, { type: 'device', id: d.host_id, data: d });
    }

    const handoffToggleBtn = document.getElementById('btnDevBulkHandoffToggle');
    const handoffPanel = document.getElementById('devBulkHandoffPanel');
    const handoffConfirmBtn = document.getElementById('btnDevBulkHandoffConfirm');
    const handoffCancelBtn = document.getElementById('btnDevBulkHandoffCancel');
    const handoffStatus = document.getElementById('devBulkHandoffStatus');
    const setHandoffPanelOpen = open => {
      if (handoffPanel) handoffPanel.hidden = !open;
      if (handoffToggleBtn) handoffToggleBtn.setAttribute('aria-expanded', open ? 'true' : 'false');
    };
    handoffToggleBtn?.addEventListener('click', () => {
      setHandoffPanelOpen(Boolean(handoffPanel && handoffPanel.hidden));
      if (handoffPanel && !handoffPanel.hidden) document.getElementById('devBulkHandoffSel')?.focus();
    });
    handoffCancelBtn?.addEventListener('click', () => {
      setHandoffPanelOpen(false);
      if (handoffStatus) { handoffStatus.textContent = ''; handoffStatus.hidden = true; handoffStatus.style.color = ''; }
    });
    handoffConfirmBtn?.addEventListener('click', async () => {
      const sel = document.getElementById('devBulkHandoffSel');
      const rawVal = String((sel && sel.value) || '').trim();
      if (handoffConfirmBtn) handoffConfirmBtn.disabled = true;
      if (handoffCancelBtn) handoffCancelBtn.disabled = true;
      if (handoffToggleBtn) handoffToggleBtn.disabled = true;
      if (handoffStatus) {
        handoffStatus.hidden = false;
        handoffStatus.style.color = 'var(--soft)';
        handoffStatus.textContent = `넘기는 중... 0/${activeAssignedTasks.length}`;
      }
      const failed = [];
      let doneCnt = 0;
      for (const task of activeAssignedTasks) {
        try {
          await assignTaskToTarget(task, rawVal);
          doneCnt += 1;
        } catch (err) {
          failed.push(`${task.title || '할일'}: ${String(err?.message || '실패')}`);
        }
        if (handoffStatus) {
          handoffStatus.textContent = `넘기는 중... ${doneCnt + failed.length}/${activeAssignedTasks.length}`;
        }
      }
      await refreshAll();
      const freshDev = (state.devices || []).find(x => x && x.host_id === d.host_id) || d;
      if (failed.length) {
        toast(`${doneCnt}개 넘김 · ${failed.length}개 실패`, 'err');
        openDeviceInspector(freshDev, { openHandoff: true });
        const errBox = document.getElementById('devBulkHandoffStatus');
        if (errBox) {
          errBox.style.color = 'var(--red)';
          errBox.textContent = `실패 ${failed.length}건 — ${failed.join(' / ')}`;
          errBox.hidden = false;
        }
      } else {
        const parsed = parseAssigneeSelection(rawVal);
        if (parsed.kind === 'human') {
          const personName = resolveHandoffPersonName(parsed.assignee_person_id);
          toast(`할일 ${doneCnt}개를 ${personName}님에게 넘겼어요.`, 'ok');
        } else {
          const destLabel = parsed.kind === 'agent'
            ? resolvePeerDisplayName(parsed.assignee_id)
            : '아무나 (담당 비우기)';
          toast(`할일 ${doneCnt}개를 ${destLabel}(으)로 넘겼어요.`, 'ok');
        }
        openDeviceInspector(freshDev, { openHandoff: false });
      }
    });

    document.getElementById('btnInspRotateTok').addEventListener('click', () => rotateDeviceToken(d.host_id));
    document.getElementById('btnInspUnregister').addEventListener('click', () => {
      const box = document.getElementById('inspUnregBox');
      box.hidden = !box.hidden;
    });
    document.getElementById('btnInspUnregCancel').addEventListener('click', () => {
      document.getElementById('inspUnregBox').hidden = true;
    });
    document.getElementById('btnInspUnregConfirm').addEventListener('click', async () => {
      const purge = Boolean(document.getElementById('chkInspPurge')?.checked);
      await unregisterDevice(d.host_id, purge);
    });
    bindBridgeInspectorEvents(() => openDeviceInspector(d));
  }
