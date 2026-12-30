
  // =========================================================
  // 뷰 ② 할일 보드 (실시간 현황 + 5열 칸반 ↔ 스윔레인 ↔ 표)
  // =========================================================
  function areaColorBadge(areaName) {
    const colors = { docs: 'indigo', shared: 'cyan', api: 'violet', web: 'ok', infra: 'warn' };
    const cls = colors[String(areaName || '').toLowerCase()] || '';
    return `<span class="badge ${cls}">${esc(areaName || '기타')}</span>`;
  }

  // 홈(04a-home-model.js)의 세는 법과 일치: 취소됨·승인 전 제안 제외
  function tasksIsUnapprovedProposal(t) {
    if (!t || typeof t !== 'object') return false;
    if (t.pending_approval === true) return true;
    if (String(t.proposal_status || '').trim().toLowerCase() === 'pending') return true;
    const proposer = String(t.proposed_by_person_id || '').trim();
    if (!proposer) return false;
    const approvedAt = t.approved_at;
    const isApproved = approvedAt !== null && approvedAt !== undefined && approvedAt !== '' && Number.isFinite(Number(approvedAt));
    return !isApproved;
  }

  function tasksIsCountable(t) {
    if (!t || typeof t !== 'object') return false;
    if (String(t.status || '').trim().toLowerCase() === 'cancelled') return false;
    return !tasksIsUnapprovedProposal(t);
  }

  function tasksIsDoing(t) {
    if (!tasksIsCountable(t)) return false;
    const st = String(t.status || '').trim().toLowerCase();
    return st === 'running' || st === 'dispatched' || st === 'accepted';
  }

  function tasksIsLate(t, nowMs = Date.now()) {
    if (!tasksIsCountable(t)) return false;
    if (isTaskProgressDoneStatus(t.status)) return false;
    if (t.overdue === true || t.is_late === true) return true;
    const due = Number(t.due_at || 0);
    return Number.isFinite(due) && due > 0 && due < nowMs;
  }

  function tasksLooksRawId(val) {
    const s = String(val || '').trim();
    if (!s) return true;
    return /^(?:mcp|dev|host|mac|win|lnx)-[a-f0-9_-]{6,}$/i.test(s)
      || /^PER-[A-Za-z0-9_-]+$/i.test(s)
      || /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i.test(s);
  }

  function tasksHostDisplayName(hostId) {
    const raw = String(hostId || '').trim();
    if (!raw) return '';
    const dev = (state.devices || []).find(d => d && String(d.host_id || '').trim() === raw);
    if (dev && dev.display_name && !tasksLooksRawId(dev.display_name)) {
      return String(dev.display_name).trim();
    }
    if (tasksLooksRawId(raw)) return '컴퓨터';
    return raw;
  }

  function tasksAssigneeDisplayHtml(t) {
    if (!t || typeof t !== 'object') return '<b>맡은 쪽 없음</b>';
    if (isHumanAssignedTask(t)) {
      const pid = String(t.assignee_person_id || '').trim();
      const rawName = String(t.assignee_person || t.assignee_name || '').trim();
      const name = (rawName && !tasksLooksRawId(rawName)) ? rawName : (resolvePeerDisplayName(pid || rawName, t) || '사람');
      return `<span class="pt-human-assignee" title="사람 담당"><span class="badge pt-human-badge">사람</span> <b>${esc(name)}</b></span>`;
    }
    if (t.assignee_host || t.assignee_id) {
      const hostLbl = tasksHostDisplayName(t.assignee_host);
      const rawPeer = String(t.assignee_id || '').trim();
      const peerLbl = rawPeer ? resolvePeerDisplayName(rawPeer, t) : '';
      const cleanPeer = (peerLbl && !tasksLooksRawId(peerLbl)) ? peerLbl : '';
      if (hostLbl && cleanPeer && hostLbl !== cleanPeer) {
        return `${esc(hostLbl)} · <b>${esc(cleanPeer)}</b>`;
      }
      return `<b>${esc(cleanPeer || hostLbl || '컴퓨터')}</b>`;
    }
    return '<b>맡은 쪽 없음</b>';
  }

  function tasksStatusLabel(st) {
    const map = {
      queued: '대기',
      requeued: '다시 대기',
      assigned: '맡음',
      dispatched: '하는 중',
      accepted: '하는 중',
      running: '하는 중',
      verifying: '검증 기다림',
      verified: '확인 대기',
      blocked: '막힘',
      failed: '실패',
      done: '끝남',
      human_closed: '사람이 끝냄',
      cancelled: '취소됨',
      active: '하는 중',
      paused: '잠시 멈춤',
      at_risk: '늦어질 수 있음',
      todo: '남음'
    };
    const raw = String(st || '').trim().toLowerCase();
    if (raw.includes('|')) {
      return raw.split('|').map(s => s.trim()).filter(Boolean).map(s => map[s] || taskStatusKo(s)).join('·');
    }
    return map[raw] || taskStatusKo(st);
  }

  function tasksNormalizeIdsFacet(rawIds) {
    if (!rawIds) return [];
    if (rawIds instanceof Set) return Array.from(rawIds).map(x => String(x || '').trim()).filter(Boolean);
    if (Array.isArray(rawIds)) return Array.from(new Set(rawIds.map(x => String(x || '').trim()).filter(Boolean)));
    if (typeof rawIds === 'string') return Array.from(new Set(rawIds.split(',').map(x => x.trim()).filter(Boolean)));
    return [];
  }

  function tasksMatchesSingleStatusToken(t, tok) {
    const st = String(t && t.status || '').trim().toLowerCase();
    if (tok === 'done') return isTaskProgressDoneStatus(st);
    if (tok === 'active' || tok === 'running') return tasksIsDoing(t);
    if (tok === 'todo') {
      return !isTaskProgressDoneStatus(st) && !tasksIsDoing(t) && st !== 'verifying' && st !== 'verified' && st !== 'blocked';
    }
    if (tok === 'unassigned') return !hasTaskAssignee(t);
    return st === tok;
  }

  function tasksMatchesStatusFilter(t, filterStatus) {
    const raw = String(filterStatus || '').trim().toLowerCase();
    if (!raw) return true;
    if (raw.includes('|')) {
      const tokens = raw.split('|').map(s => s.trim()).filter(Boolean);
      if (!tokens.length) return true;
      return tokens.some(tok => tasksMatchesSingleStatusToken(t, tok));
    }
    if (raw === 'blocked') {
      const st = String(t && t.status || '').trim().toLowerCase();
      return st === 'blocked' || st === 'failed';
    }
    return tasksMatchesSingleStatusToken(t, raw);
  }

  function tasksMatchesAssignee(t, val) {
    const v = String(val || '').trim();
    if (!v) return true;
    if (v === '__unassigned__' || v === 'unassigned' || v === 'none') {
      return !hasTaskAssignee(t);
    }
    if (v.startsWith('human:')) {
      const pid = v.slice(6).trim();
      return isHumanAssignedTask(t) && (
        String(t.assignee_person_id || '').trim() === pid
        || String(t.assignee_id || '').trim() === pid
        || String(t.assignee_person || '').trim() === pid
      );
    }
    if (v.startsWith('host:')) {
      const hid = v.slice(5).trim();
      if (String(t.assignee_host || t.host_id || '').trim() === hid) return true;
      const dev = (state.devices || []).find(d => d && String(d.host_id || '').trim() === hid);
      if (dev && !isHumanAssignedTask(t) && t.assignee_id) {
        const aid = String(t.assignee_id).trim();
        return (dev.members || []).some(m => m && (String(m.peer_id || '').trim() === aid || String(m.agent_id || '').trim() === aid));
      }
      return false;
    }
    if (v.startsWith('agent:')) {
      const aid = v.slice(6).trim();
      return !isHumanAssignedTask(t) && String(t.assignee_id || '').trim() === aid;
    }
    return String(t.assignee_person_id || '').trim() === v
      || String(t.assignee_id || '').trim() === v
      || String(t.assignee_host || '').trim() === v;
  }

  function tasksEmptyFacets() {
    return { status: '', priority: '', area: '', assignee: '', host: '', late: false, blockedOnly: false, withPrOnly: false, mineOnly: false, ids: [] };
  }

  function tasksFormatDueKo(dueAt, nowMs = Date.now()) {
    if (dueAt === null || dueAt === undefined || dueAt === '') return '';
    if (typeof formatDueKo === 'function') {
      const formatted = formatDueKo(dueAt);
      if (formatted) return String(formatted);
    }
    const ms = Number(dueAt);
    if (!Number.isFinite(ms) || ms <= 0) return '';
    const dueDate = new Date(ms);
    if (Number.isNaN(dueDate.getTime())) return '';
    const today = new Date(nowMs);
    today.setHours(0, 0, 0, 0);
    const dueDay = new Date(dueDate.getFullYear(), dueDate.getMonth(), dueDate.getDate());
    const diffDays = Math.round((dueDay.getTime() - today.getTime()) / 86400000);
    if (diffDays < 0) return `${Math.abs(diffDays)}일 지남`;
    if (diffDays === 0) return '오늘';
    if (diffDays === 1) return '내일';
    if (diffDays <= 7) return `${diffDays}일 남음`;
    return `${dueDate.getMonth() + 1}월 ${dueDate.getDate()}일`;
  }

  function tasksSubjectParticle(word) {
    const s = String(word || '').trim();
    if (!s) return '이';
    const ch = s.charCodeAt(s.length - 1);
    if (ch >= 0xAC00 && ch <= 0xD7A3) return ((ch - 0xAC00) % 28 === 0) ? '가' : '이';
    return '이';
  }

  function tasksObjectParticle(word) {
    const s = String(word || '').trim();
    if (!s) return '을';
    const ch = s.charCodeAt(s.length - 1);
    if (ch >= 0xAC00 && ch <= 0xD7A3) return ((ch - 0xAC00) % 28 === 0) ? '를' : '을';
    return '을';
  }

  function tasksParseDeps(val) {
    if (typeof parseList === 'function') return parseList(val).map(x => String(x || '').trim()).filter(Boolean);
    if (Array.isArray(val)) return val.map(x => String(x || '').trim()).filter(Boolean);
    if (!val) return [];
    try { const p = JSON.parse(val); return Array.isArray(p) ? p.map(x => String(x || '').trim()).filter(Boolean) : []; } catch { return []; }
  }

  function tasksResolveUnresolvedDeps(t) {
    if (!t || typeof t !== 'object') return [];
    const depIds = tasksParseDeps(t.depends_on);
    if (!depIds.length) return [];
    const selfId = String(t.task_id || '').trim();
    const byId = new Map((state.tasks || []).filter(x => x && x.task_id).map(x => [String(x.task_id).trim(), x]));
    const out = [];
    const seen = new Set();
    for (const did of depIds) {
      if (!did || did === selfId || seen.has(did)) continue;
      seen.add(did);
      const depTask = byId.get(did);
      if (depTask) {
        const st = String(depTask.status || '').trim().toLowerCase();
        if (isTaskProgressDoneStatus(st) || st === 'cancelled') continue;
        const cleanTitle = String(depTask.title || '').trim();
        out.push({ id: depTask.task_id, title: cleanTitle && !tasksLooksRawId(cleanTitle) ? cleanTitle : '앞선 할일' });
      } else {
        out.push({ id: did, title: '앞선 할일' });
      }
    }
    return out;
  }

  function tasksFormatWaitingHint(unresolved) {
    if (!Array.isArray(unresolved) || !unresolved.length) return null;
    if (unresolved.length === 1) {
      const fullTitle = unresolved[0].title || '앞선 할일';
      const shortTitle = truncText(fullTitle, 20);
      return {
        text: `${shortTitle}${tasksObjectParticle(fullTitle)} 기다려요`,
        title: `앞선 할일 기다리는 중: ${fullTitle}`
      };
    }
    const first = unresolved[0].title || '앞선 할일';
    const shortFirst = truncText(first, 14);
    return {
      text: `${shortFirst} 외 ${unresolved.length - 1}개를 기다려요`,
      title: `앞선 할일 기다리는 중: ${unresolved.map(d => d.title).join(', ')}`
    };
  }

  function tasksWouldCreateDepCycle(taskId, candidateId, allTasks) {
    const srcId = String(taskId || '').trim();
    const candId = String(candidateId || '').trim();
    if (!srcId || !candId || srcId === candId) return true;
    const byId = new Map((allTasks || []).filter(x => x && x.task_id).map(x => [String(x.task_id).trim(), x]));
    const visited = new Set();
    const stack = [candId];
    while (stack.length) {
      const cur = stack.pop();
      if (cur === srcId) return true;
      if (visited.has(cur)) continue;
      visited.add(cur);
      const node = byId.get(cur);
      if (!node) continue;
      for (const nextId of tasksParseDeps(node.depends_on)) {
        if (!visited.has(nextId)) stack.push(nextId);
      }
    }
    return false;
  }

  function tasksClearSearchInputUi() {
    state.search = '';
    const sInp = document.getElementById('globalSearchInput');
    const sClr = document.getElementById('btnClearSearch');
    const sKbd = document.getElementById('searchKbdHint');
    if (sInp) sInp.value = '';
    if (sClr) sClr.hidden = true;
    if (sKbd) sKbd.hidden = false;
  }

  function loadTaskBoardPrefs() {
    let wip = {};
    try {
      const saved = JSON.parse(localStorage.getItem('pt.kanban.wip') || 'null');
      if (saved && typeof saved === 'object') {
        Object.entries(saved).forEach(([k, v]) => {
          const n = Number(v);
          if (Number.isFinite(n) && n > 0) wip[k] = n;
        });
      }
    } catch {}
    return {
      wip,
      compact: (() => { try { return localStorage.getItem('pt.tasks.compact') === '1'; } catch { return false; } })(),
      sort: (() => { try { return localStorage.getItem('pt.tasks.sort') || 'priority'; } catch { return 'priority'; } })(),
      hideEmpty: (() => { try { return localStorage.getItem('pt.kanban.hideEmpty') === '1'; } catch { return false; } })(),
      groupBy: (() => { try { return localStorage.getItem('pt.matrix.group') || 'area'; } catch { return 'area'; } })(),
    };
  }

  function nextQuickStatus(curStatus) {
    if (curStatus === 'queued' || curStatus === 'requeued' || curStatus === 'assigned') return 'running';
    if (curStatus === 'dispatched' || curStatus === 'accepted' || curStatus === 'running') return 'verifying';
    if (curStatus === 'verifying' || curStatus === 'verified') return 'done';
    if (curStatus === 'blocked' || curStatus === 'failed') return 'queued';
    return null;
  }

  function tasksSafeSortOrder(t) {
    const raw = t && t.sort_order;
    if (raw === null || raw === undefined || raw === '') return 0;
    const n = Number(raw);
    return Number.isFinite(n) ? Math.trunc(n) : 0;
  }

  function tasksPickupPrioRank(p) {
    const key = String(p || 'P1').toUpperCase();
    return ({ P0: 0, P1: 1, P2: 2 }[key] ?? 9);
  }

  function tasksNormPriority(p) {
    const key = String(p || 'P1').toUpperCase();
    return (key === 'P0' || key === 'P1' || key === 'P2') ? key : 'P1';
  }

  // Match backend pickup order: claim.rs next_tasks sorts by priority, stable over list_tasks (sort_order ASC, created_at ASC)
  function tasksPickupCompare(a, b) {
    const pDiff = tasksPickupPrioRank(a.priority) - tasksPickupPrioRank(b.priority);
    if (pDiff) return pDiff;
    const sDiff = tasksSafeSortOrder(a) - tasksSafeSortOrder(b);
    if (sDiff) return sDiff;
    return (Number(a.created_at) || 0) - (Number(b.created_at) || 0);
  }

  async function tasksReorderQueued(orderedTasks, movedTaskId, toIdx) {
    if (!Array.isArray(orderedTasks) || orderedTasks.length < 2) return;
    const fromIdx = orderedTasks.findIndex(t => t && t.task_id === movedTaskId);
    if (fromIdx < 0 || toIdx < 0 || toIdx >= orderedTasks.length || fromIdx === toIdx) return;
    const nextOrder = orderedTasks.slice();
    const [moved] = nextOrder.splice(fromIdx, 1);
    nextOrder.splice(toIdx, 0, moved);
    const oldPrio = tasksNormPriority(moved.priority);
    let newPrio = oldPrio;
    const prev = nextOrder[toIdx - 1];
    const next = nextOrder[toIdx + 1];
    if (prev && tasksPickupPrioRank(newPrio) < tasksPickupPrioRank(prev.priority)) {
      newPrio = tasksNormPriority(prev.priority);
    }
    if (next && tasksPickupPrioRank(newPrio) > tasksPickupPrioRank(next.priority)) {
      newPrio = tasksNormPriority(next.priority);
    }
    try {
      for (let i = 0; i < nextOrder.length; i++) {
        const item = nextOrder[i];
        const wantedSort = (i + 1) * 10;
        const patch = {};
        if (tasksSafeSortOrder(item) !== wantedSort) patch.sort_order = wantedSort;
        if (item.task_id === movedTaskId && newPrio !== oldPrio) patch.priority = newPrio;
        if (Object.keys(patch).length > 0) {
          await api(`/api/tasks/${encodeURIComponent(item.task_id)}`, {
            method: 'PATCH',
            body: JSON.stringify(patch)
          });
        }
      }
      const prioNote = newPrio !== oldPrio ? ` · 중요도 ${newPrio}로 바꿈` : '';
      toast(`가져갈 순서를 ${toIdx + 1}번째로 바꿨어요${prioNote}`, 'ok');
      await refreshAll();
    } catch (err) {
      toast(err.message || '순서를 바꾸지 못했어요.', 'err');
    }
  }

  function tasksQuickDueDateMs(preset, nowMs = Date.now()) {
    const p = String(preset || '').trim().toLowerCase();
    if (p === 'none' || p === '') return null;
    const base = new Date(nowMs);
    base.setHours(0, 0, 0, 0);
    const dow = base.getDay();
    let addDays = 0;
    if (p === 'tomorrow') {
      addDays = 1;
    } else if (p === 'this_friday') {
      if (dow === 5) addDays = 7;
      else if (dow === 6) addDays = 6;
      else if (dow === 0) addDays = 5;
      else addDays = 5 - dow;
    } else if (p === 'next_monday') {
      addDays = dow === 0 ? 1 : (8 - dow);
    } else {
      return null;
    }
    const target = new Date(base.getFullYear(), base.getMonth(), base.getDate() + addDays, 23, 59, 59, 999);
    return target.getTime();
  }

  function tasksDuePresetLabel(preset) {
    return ({
      tomorrow: '내일',
      this_friday: '이번 금요일',
      next_monday: '다음 월요일',
      none: '마감 없음',
    })[String(preset || '').trim().toLowerCase()] || '마감';
  }

  async function tasksPatchDueDate(task, nextDueMs, opts = {}) {
    if (!task || !task.task_id) return null;
    const payload = { due_at: nextDueMs };
    if (task.version !== undefined && task.version !== null && Number.isFinite(Number(task.version))) {
      payload.expected_version = Number(task.version);
    }
    const r = await api(`/api/tasks/${encodeURIComponent(task.task_id)}`, {
      method: 'PATCH',
      body: JSON.stringify(payload),
    });
    const label = opts.label || (nextDueMs === null ? '마감 없음' : tasksFormatDueKo(nextDueMs) || fmtDate(nextDueMs));
    toast(`"${truncText(task.title || '할일', 22)}" 마감 → ${label}`, 'ok', undoToastAction(r?._undoEntryId));
    await refreshAll();
    const fresh = (state.tasks || []).find(x => x && x.task_id === task.task_id) || task;
    if (typeof opts.onDone === 'function') await opts.onDone(fresh, r);
    return r;
  }

  function openTaskDuePopover(anchorEl, task, opts = {}) {
    if (!task || !task.task_id || !anchorEl) return;
    const prev = document.getElementById('ptDuePop');
    if (prev) {
      const sameAnchor = prev._anchorEl === anchorEl;
      if (typeof prev._cleanup === 'function') prev._cleanup();
      else prev.remove();
      if (sameAnchor) return;
    }
    const rect = anchorEl.getBoundingClientRect();
    const pop = document.createElement('div');
    pop.id = 'ptDuePop';
    pop.className = 'pln-col-pop';
    pop._anchorEl = anchorEl;
    pop.setAttribute('role', 'dialog');
    pop.setAttribute('aria-label', `${task.title || '할일'} 마감 날짜 바꾸기`);
    pop.style.cssText = `min-width:190px;padding:8px;display:flex;flex-direction:column;gap:4px;z-index:1200;left:${Math.min(window.innerWidth - 208, Math.max(12, rect.left))}px;top:${Math.min(window.innerHeight - 250, Math.max(12, rect.bottom + 6))}px`;
    const curIso = fmtIsoInput(task.due_at);
    pop.innerHTML = `
      <div class="muted" style="font-size:11px;padding:0 4px 2px">마감 다시 정하기</div>
      <button type="button" class="btn sm ghost" data-due-preset="tomorrow" style="justify-content:flex-start;width:100%">내일</button>
      <button type="button" class="btn sm ghost" data-due-preset="this_friday" style="justify-content:flex-start;width:100%">이번 금요일</button>
      <button type="button" class="btn sm ghost" data-due-preset="next_monday" style="justify-content:flex-start;width:100%">다음 월요일</button>
      <label style="display:flex;flex-direction:column;gap:3px;padding:4px 4px 2px;font-size:11px;color:var(--soft)">
        <span>날짜 고르기</span>
        <input type="date" id="ptDuePickInp" class="f-input" value="${esc(curIso)}" aria-label="마감 날짜 직접 고르기" style="font-size:12px;padding:4px 6px">
      </label>
      <button type="button" class="btn sm ghost" data-due-preset="none" style="justify-content:flex-start;width:100%;color:var(--soft)">마감 없음</button>
      <div id="ptDuePopErr" class="pt-inline-err" role="alert" style="font-size:11px;padding:0 4px" hidden></div>
    `;
    document.body.appendChild(pop);
    const ac = new AbortController();
    const closePop = (restoreFocus = false) => {
      ac.abort();
      pop.remove();
      if (restoreFocus && anchorEl && anchorEl.isConnected) {
        try { anchorEl.focus(); } catch {}
      }
    };
    pop._cleanup = () => closePop(false);
    const applyDue = async (nextMs, label) => {
      const errEl = pop.querySelector('#ptDuePopErr');
      if (errEl) { errEl.textContent = ''; errEl.hidden = true; }
      pop.querySelectorAll('button, input').forEach(node => { node.disabled = true; });
      try {
        await tasksPatchDueDate(task, nextMs, { label, onDone: opts.onDone });
        closePop(false);
      } catch (err) {
        if (errEl) {
          errEl.textContent = (err && err.message) ? err.message : '마감을 바꾸지 못했어요.';
          errEl.hidden = false;
        }
        pop.querySelectorAll('button, input').forEach(node => { node.disabled = false; });
        toast((err && err.message) ? err.message : '마감을 바꾸지 못했어요.', 'err');
      }
    };
    pop.querySelectorAll('[data-due-preset]').forEach(btn => {
      btn.addEventListener('click', e => {
        e.preventDefault();
        e.stopPropagation();
        const preset = btn.dataset.duePreset;
        applyDue(tasksQuickDueDateMs(preset), tasksDuePresetLabel(preset));
      });
    });
    const dateInp = pop.querySelector('#ptDuePickInp');
    dateInp?.addEventListener('change', () => {
      const v = String(dateInp.value || '').trim();
      if (!v) {
        applyDue(null, '마감 없음');
        return;
      }
      const ms = parseIsoDateMs(v, true);
      if (ms !== null && Number.isFinite(ms)) applyDue(ms, v);
    });
    dateInp?.addEventListener('keydown', ev => {
      const ime = (typeof isImeComposing === 'function') ? isImeComposing(ev) : Boolean(ev && (ev.isComposing || ev.keyCode === 229 || ev.which === 229));
      if (ime) return;
      if (ev.key === 'Escape') {
        ev.preventDefault();
        ev.stopPropagation();
        closePop(true);
      }
    });
    requestAnimationFrame(() => {
      pop.querySelector('[data-due-preset="tomorrow"]')?.focus();
    });
    setTimeout(() => {
      document.addEventListener('click', ev => {
        if (!pop.contains(ev.target) && ev.target !== anchorEl) closePop(false);
      }, { signal: ac.signal });
      window.addEventListener('keydown', ev => {
        const ime = (typeof isImeComposing === 'function') ? isImeComposing(ev) : Boolean(ev && (ev.isComposing || ev.keyCode === 229 || ev.which === 229));
        if (ime) return;
        if (ev.key === 'Escape') {
          ev.preventDefault();
          closePop(true);
        }
      }, { signal: ac.signal });
    }, 0);
  }
  function openTaskDepsPicker(anchorEl, task, opts = {}) {
    if (!task || !task.task_id) return;
    const prev = document.getElementById('ptDepsPop');
    if (prev) {
      const sameAnchor = anchorEl && prev._anchorEl === anchorEl;
      if (typeof prev._cleanup === 'function') prev._cleanup();
      else prev.remove();
      if (sameAnchor) return;
    }
    const tid = String(task.task_id);
    const getLiveTask = () => (state.tasks || []).find(x => x && String(x.task_id) === tid) || task;
    let draftDeps = tasksParseDeps(getLiveTask().depends_on);
    let query = '';
    let saving = false;

    const pop = document.createElement('div');
    pop.id = 'ptDepsPop';
    pop.className = 'pln-col-pop';
    pop._anchorEl = anchorEl || null;
    pop.setAttribute('role', 'dialog');
    pop.setAttribute('aria-label', `${task.title || '할일'} 앞선 일 고르기`);
    const rect = anchorEl && anchorEl.getBoundingClientRect ? anchorEl.getBoundingClientRect() : null;
    const popW = 296;
    const left = rect
      ? Math.min(window.innerWidth - popW - 12, Math.max(12, rect.left))
      : Math.max(12, Math.round((window.innerWidth - popW) / 2));
    const top = rect
      ? Math.min(window.innerHeight - 360, Math.max(12, rect.bottom + 6))
      : Math.max(48, Math.round((window.innerHeight - 360) / 2));
    pop.style.cssText = `width:${popW}px;max-width:calc(100vw - 24px);padding:10px;display:flex;flex-direction:column;gap:8px;z-index:1200;left:${left}px;top:${top}px`;
    pop.innerHTML = `
      <div style="display:flex;align-items:center;justify-content:space-between;gap:8px">
        <b style="font-size:12.5px">앞선 일 고르기</b>
        <button type="button" class="btn xs ghost" data-deps-close="1" aria-label="닫기" style="padding:0 6px">✕</button>
      </div>
      <div class="muted" style="font-size:11px;overflow:hidden;text-overflow:ellipsis;white-space:nowrap">${esc(task.title || '할일')}</div>
      <input type="search" id="ptDepsSearchInp" class="f-input" placeholder="할일 이름으로 찾기…" aria-label="앞선 할일 이름으로 찾기" autocomplete="off" style="font-size:12px;padding:5px 8px">
      <div id="ptDepsSelected" style="display:flex;flex-wrap:wrap;gap:4px;min-height:20px" aria-label="고른 앞선 일"></div>
      <div id="ptDepsList" role="listbox" aria-label="할일 후보" style="display:flex;flex-direction:column;gap:2px;max-height:190px;overflow-y:auto;border-top:1px solid var(--border);padding-top:6px"></div>
      <div id="ptDepsPopErr" class="pt-inline-err" role="alert" style="font-size:11px" hidden></div>
    `;
    document.body.appendChild(pop);

    const ac = new AbortController();
    const closePop = (restoreFocus = false) => {
      ac.abort();
      pop.remove();
      if (restoreFocus && anchorEl && anchorEl.isConnected) {
        try { anchorEl.focus(); } catch {}
      }
    };
    pop._cleanup = () => closePop(false);

    const resolveDepLabel = id => {
      const hit = (state.tasks || []).find(x => x && String(x.task_id) === String(id));
      if (!hit) return '알 수 없는 할일';
      const title = String(hit.title || '').trim();
      return title && !tasksLooksRawId(title) ? title : '앞선 할일';
    };

    const setErr = msg => {
      const errEl = pop.querySelector('#ptDepsPopErr');
      if (!errEl) return;
      errEl.textContent = msg || '';
      errEl.hidden = !msg;
    };

    const persistDeps = async nextDeps => {
      if (saving) return;
      const prevDeps = draftDeps.slice();
      draftDeps = nextDeps.slice();
      saving = true;
      setErr('');
      renderPickerLists();
      try {
        const live = getLiveTask();
        const payload = { depends_on: nextDeps };
        if (live && live.version !== undefined && live.version !== null && Number.isFinite(Number(live.version))) {
          payload.expected_version = Number(live.version);
        }
        const r = await api(`/api/tasks/${encodeURIComponent(tid)}`, {
          method: 'PATCH',
          body: JSON.stringify(payload),
        });
        if (live) live.depends_on = nextDeps.slice();
        toast(`"${truncText(task.title || '할일', 18)}" 앞선 일을 저장했어요`, 'ok', undoToastAction(r?._undoEntryId));
        if (typeof opts.onChange === 'function') await opts.onChange(nextDeps.slice(), r);
        await refreshAll();
        const refreshed = getLiveTask();
        draftDeps = tasksParseDeps(refreshed.depends_on);
      } catch (err) {
        draftDeps = prevDeps;
        const msg = (err && err.message) ? err.message : '앞선 일을 저장하지 못했어요.';
        setErr(msg);
        toast(msg, 'err');
      } finally {
        saving = false;
        if (pop.isConnected) renderPickerLists();
      }
    };

    const renderPickerLists = () => {
      const selEl = pop.querySelector('#ptDepsSelected');
      const listEl = pop.querySelector('#ptDepsList');
      if (!selEl || !listEl) return;
      if (draftDeps.length) {
        selEl.innerHTML = draftDeps.map(did => {
          const lbl = resolveDepLabel(did);
          return `<span class="badge cyan" style="display:inline-flex;align-items:center;gap:4px;max-width:100%"><span style="overflow:hidden;text-overflow:ellipsis;white-space:nowrap">${esc(truncText(lbl, 22))}</span><button type="button" data-dep-rm="${esc(did)}" ${saving ? 'disabled' : ''} aria-label="${esc(lbl)} 빼기" style="appearance:none;-webkit-appearance:none;background:transparent;border:0;color:inherit;padding:0 1px;cursor:pointer;font-size:12px;line-height:1">×</button></span>`;
        }).join('');
      } else {
        selEl.innerHTML = '<span class="muted" style="font-size:11px">고른 앞선 일이 없어요.</span>';
      }
      const q = query.trim().toLowerCase();
      const allTasks = state.tasks || [];
      const draftSet = new Set(draftDeps);
      const candidates = allTasks.filter(t => {
        if (!t || !t.task_id) return false;
        const id = String(t.task_id);
        if (id === tid) return false;
        if (String(t.status || '').toLowerCase() === 'cancelled') return false;
        if (!q) return true;
        const title = String(t.title || '').toLowerCase();
        const area = String(t.area_name || '').toLowerCase();
        return title.includes(q) || area.includes(q);
      });
      candidates.sort((a, b) => {
        const aSel = draftSet.has(String(a.task_id)) ? 0 : 1;
        const bSel = draftSet.has(String(b.task_id)) ? 0 : 1;
        if (aSel !== bSel) return aSel - bSel;
        const aDone = isTaskProgressDoneStatus(a.status) ? 1 : 0;
        const bDone = isTaskProgressDoneStatus(b.status) ? 1 : 0;
        if (aDone !== bDone) return aDone - bDone;
        return String(a.title || '').localeCompare(String(b.title || ''), 'ko');
      });
      const shown = candidates.slice(0, 30);
      if (!shown.length) {
        listEl.innerHTML = '<div class="muted" style="font-size:11.5px;padding:10px 4px;text-align:center">찾은 할일이 없어요.</div>';
      } else {
        listEl.innerHTML = shown.map(cand => {
          const cid = String(cand.task_id);
          const picked = draftSet.has(cid);
          const wouldCycle = !picked && tasksWouldCreateDepCycle(tid, cid, allTasks);
          const lbl = resolveDepLabel(cid);
          const doneTag = isTaskProgressDoneStatus(cand.status) ? '<span class="muted" style="font-size:10px;flex-shrink:0">끝남</span>' : '';
          const cycleTag = wouldCycle ? '<span class="muted" style="font-size:10px;flex-shrink:0">서로 대기</span>' : '';
          return `<button type="button" class="btn xs ghost" role="option" aria-selected="${picked ? 'true' : 'false'}" data-dep-toggle="${esc(cid)}" ${(saving || wouldCycle) ? 'disabled' : ''} title="${esc(wouldCycle ? '서로 기다리게 되어 고를 수 없어요' : lbl)}" style="justify-content:space-between;width:100%;gap:6px;text-align:left;${picked ? 'background:var(--cyan-bg);color:var(--text);font-weight:700' : ''}"><span style="overflow:hidden;text-overflow:ellipsis;white-space:nowrap;min-width:0">${picked ? '✓ ' : ''}${esc(lbl)}</span>${doneTag}${cycleTag}</button>`;
        }).join('');
      }
      selEl.querySelectorAll('[data-dep-rm]').forEach(btn => {
        btn.addEventListener('click', e => {
          e.preventDefault();
          e.stopPropagation();
          const rmId = btn.dataset.depRm;
          persistDeps(draftDeps.filter(x => x !== rmId));
        });
      });
      listEl.querySelectorAll('[data-dep-toggle]').forEach(btn => {
        btn.addEventListener('click', e => {
          e.preventDefault();
          e.stopPropagation();
          const toggleId = btn.dataset.depToggle;
          if (!toggleId) return;
          const next = draftDeps.includes(toggleId)
            ? draftDeps.filter(x => x !== toggleId)
            : [...draftDeps, toggleId];
          persistDeps(next);
        });
      });
    };

    renderPickerLists();

    pop.querySelector('[data-deps-close]')?.addEventListener('click', e => {
      e.preventDefault();
      e.stopPropagation();
      closePop(true);
    });
    const searchInp = pop.querySelector('#ptDepsSearchInp');
    searchInp?.addEventListener('input', () => {
      query = searchInp.value || '';
      renderPickerLists();
    });
    searchInp?.addEventListener('keydown', ev => {
      const ime = (typeof isImeComposing === 'function') ? isImeComposing(ev) : Boolean(ev && (ev.isComposing || ev.keyCode === 229 || ev.which === 229));
      if (ime) return;
      if (ev.key === 'Escape') {
        ev.preventDefault();
        ev.stopPropagation();
        closePop(true);
      } else if (ev.key === 'Enter') {
        ev.preventDefault();
        const firstOpt = pop.querySelector('#ptDepsList [data-dep-toggle]:not([disabled])');
        if (firstOpt) firstOpt.click();
      }
    });
    requestAnimationFrame(() => {
      searchInp?.focus();
    });
    setTimeout(() => {
      document.addEventListener('click', ev => {
        if (!pop.contains(ev.target) && ev.target !== anchorEl) closePop(false);
      }, { signal: ac.signal });
      window.addEventListener('keydown', ev => {
        const ime = (typeof isImeComposing === 'function') ? isImeComposing(ev) : Boolean(ev && (ev.isComposing || ev.keyCode === 229 || ev.which === 229));
        if (ime) return;
        if (ev.key === 'Escape') {
          ev.preventDefault();
          closePop(true);
        }
      }, { signal: ac.signal });
    }, 0);
  }
  if (typeof window !== 'undefined') {
    window.tasksQuickDueDateMs = tasksQuickDueDateMs;
    window.openTaskDuePopover = openTaskDuePopover;
    window.openTaskDepsPicker = openTaskDepsPicker;
    window.tasksResolveUnresolvedDeps = tasksResolveUnresolvedDeps;
  }

  function taskCardHtml(t, cardOpts = null) {
    const inspOpen = isMobileViewport()
      ? Boolean(document.getElementById('rightInspector')?.classList.contains('mob-open'))
      : Boolean(state.desktopInspOpen);
    const isSel = inspOpen && state.selected && state.selected.id === t.task_id;
    const isChecked = Boolean(state.selectedTasks && state.selectedTasks.has(t.task_id));
    const prefs = loadTaskBoardPrefs();
    const isDoneCard = isTaskProgressDoneStatus(t.status);
    const isCancelledCard = String(t.status || '').toLowerCase() === 'cancelled';
    const isOneWay = t.merge_danger_door === 'one-way' || t.priority === 'P0';
    const nextSt = nextQuickStatus(t.status);
    const canCancelCard = !isCancelledCard && !isDoneCard;
    const pickupOrder = (cardOpts && Number.isInteger(cardOpts.pickupIndex)) ? cardOpts.pickupIndex : null;
    const pickupTotal = (cardOpts && Number.isInteger(cardOpts.pickupTotal)) ? cardOpts.pickupTotal : 0;
    const uxiCtx = [];
    if (t.spec_path || t.spec_url) uxiCtx.push({ icon: 'file', text: '설계' });
    if (t.issue_number) uxiCtx.push({ icon: '', text: `#${t.issue_number}` });
    if (Number(t.checklist_total || 0) > 0) uxiCtx.push({ icon: '', text: `✓ ${t.checklist_done || 0}/${t.checklist_total}` });
    if (Number(t.comment_count || 0) > 0) uxiCtx.push({ icon: 'chat', text: `${t.comment_count}` });
    const uxiAssigneeHtml = tasksAssigneeDisplayHtml(t);
    const isBlockedCard = t.status === 'blocked' || t.status === 'failed';
    const isLateCard = tasksIsLate(t);
    const unresolvedDeps = (!isDoneCard && !isCancelledCard) ? tasksResolveUnresolvedDeps(t) : [];
    const waitingHint = tasksFormatWaitingHint(unresolvedDeps);
    const dueLabel = tasksFormatDueKo(t.due_at);
    const dueBadgeHtml = isLateCard
      ? `<button type="button" class="badge warn tc-due tabular-nums" data-due-pop="${esc(t.task_id)}" aria-haspopup="dialog" title="${dueLabel ? `마감: ${esc(fmtIsoInput(t.due_at))} · 눌러서 다시 정하기` : '마감 지남 · 눌러서 다시 정하기'}">${esc(dueLabel || '늦음')}</button>`
      : (dueLabel && !isDoneCard && !isCancelledCard
        ? `<button type="button" class="badge ${dueLabel === '오늘' || dueLabel === '내일' ? 'warn' : ''} tc-due tabular-nums" data-due-pop="${esc(t.task_id)}" aria-haspopup="dialog" title="마감: ${esc(fmtIsoInput(t.due_at))} · 눌러서 다시 정하기">${esc(dueLabel)}</button>`
        : '');
    const prBadgeHtml = t.pr_number
      ? refHtml({ kind: 'pr', id: String(t.pr_number), label: `PR #${t.pr_number}`, cls: 'badge cyan tc-id', title: `PR #${t.pr_number} 상세 열기` })
      : '';
    return `
      <div class="task-card ${isSel ? 'selected' : ''} ${isChecked ? 'is-checked' : ''} ${isDoneCard ? 'is-done' : ''} ${isCancelledCard ? 'is-cancelled' : ''} ${prefs.compact ? 'compact-card' : ''}" data-task-id="${esc(t.task_id)}" data-ref="task:${esc(t.task_id)}" data-nav-row="task:${esc(t.task_id)}"${pickupOrder !== null ? ` data-pickup-idx="${pickupOrder}"` : ''} draggable="true">
        ${nextSt ? `<div class="tc-hover-bar">
          <button type="button" class="tc-qbtn" data-tc-adv="${esc(t.task_id)}" data-tc-next="${esc(nextSt)}" title="다음 단계(${esc(tasksStatusLabel(nextSt))})로 옮기기" aria-label="다음 단계로 옮기기">→</button>
        </div>` : ''}
        <div class="tc-top">
          <div style="display:flex;align-items:center;gap:4px;min-width:0;flex-wrap:wrap;overflow:visible">
            <label class="tc-chk-wrap" onclick="event.stopPropagation()">
              <input type="checkbox" class="tc-chk" data-tc-chk="${esc(t.task_id)}" ${isChecked ? 'checked' : ''} aria-label="${esc(t.title)} 선택">
            </label>
            ${pickupOrder !== null ? `<span class="badge cyan tabular-nums" title="에이전트가 가져갈 순서 ${pickupOrder + 1}번째" aria-label="가져갈 순서 ${pickupOrder + 1}번째">${pickupOrder + 1}</span>` : ''}
            ${areaColorBadge(t.area_name || t.area_id)}
            ${isOneWay ? `<span class="badge danger" title="중요 / P0">꼭 확인</span>` : ''}
            ${dueBadgeHtml}
            ${isTaskQuietOrStuck(t) ? `<span class="badge warn" title="${esc(taskStuckReasonKo(t))}">신호 없음</span>` : ''}
            ${!isTaskQuietOrStuck(t) && t.no_progress === true ? `<span class="badge warn tabular-nums" title="${esc(taskNoProgressReasonKo(t))}">${esc(taskNoProgressReasonKo(t))}</span>` : ''}
            ${t.status === 'human_closed' ? statusBadge('human_closed') : ''}
          </div>
          ${prBadgeHtml}
        </div>
        <button type="button" class="tc-title task-title" data-tc-open="${esc(t.task_id)}" style="text-align:left;width:100%;padding:0;margin:0;background:transparent;border:0;color:inherit">${esc(t.title)}</button>
        ${waitingHint ? `<button type="button" class="tc-dep-hint" data-tc-deps="${esc(t.task_id)}" aria-haspopup="dialog" title="${esc(waitingHint.title)} · 눌러서 앞선 일 바꾸기" style="appearance:none;-webkit-appearance:none;display:block;width:100%;text-align:left;background:transparent;border:0;padding:2px 0 0;margin:0;font-size:11px;font-weight:600;color:var(--amber, var(--soft));overflow:hidden;text-overflow:ellipsis;white-space:nowrap;cursor:pointer">${esc(waitingHint.text)}</button>` : ''}
        ${isBlockedCard ? `<div class="tc-block-reason muted" style="font-size:11px;margin-top:3px">막힌 까닭: ${esc(resolveBlockReasonLabel(t))}</div>` : ''}
        ${uxiCtx.length ? `<div class="uxi-card-ctx">${uxiCtx.map(c => `<span class="uxi-ctx-chip">${c.icon ? `${icoSvg(c.icon, 11)} ` : ''}${esc(c.text)}</span>`).join('')}</div>` : ''}
        <div class="tc-foot">
          <span class="mono soft tc-assignee">${uxiAssigneeHtml}</span>
          <span class="tc-actions ${isBlockedCard ? 'w2-blocked-acts' : ''}">
            ${pickupOrder !== null && pickupTotal > 1 ? `<button type="button" class="btn xs ghost" data-tc-qmove="up" data-task-id="${esc(t.task_id)}" ${pickupOrder === 0 ? 'disabled' : ''} title="위로 올리기" aria-label="${esc(t.title)} 위로 올리기" style="padding:0 5px">↑</button><button type="button" class="btn xs ghost" data-tc-qmove="dn" data-task-id="${esc(t.task_id)}" ${pickupOrder === pickupTotal - 1 ? 'disabled' : ''} title="아래로 내리기" aria-label="${esc(t.title)} 아래로 내리기" style="padding:0 5px">↓</button>` : ''}
            ${isBlockedCard ? `<button type="button" class="tc-blockreason-btn" data-tc-blockreason="${esc(t.task_id)}" title="이력에서 막힌 까닭 확인" aria-label="${esc(t.title)} 막힌 까닭 보기">까닭 보기</button>` : ''}
            ${isBlockedCard && nextSt ? `<button type="button" class="tc-unblock-btn" data-tc-adv="${esc(t.task_id)}" data-tc-next="${esc(nextSt)}" title="막힘 풀고 ${esc(tasksStatusLabel(nextSt))} 단계로 옮기기" aria-label="${esc(t.title)} 막힘 풀기">풀기 →</button>` : ''}
            ${!isBlockedCard && canCancelCard && !waitingHint ? `<button type="button" class="btn xs ghost" data-tc-deps="${esc(t.task_id)}" aria-haspopup="dialog" title="앞선 일 고르기" aria-label="${esc(t.title)} 앞선 일 고르기" style="padding:0 6px">앞선 일</button>` : ''}
            ${canCancelCard ? `<button type="button" class="btn xs ghost" data-tc-cancel="${esc(t.task_id)}" title="안 하기로 표시" aria-label="${esc(t.title)} 안 하기로" style="padding:0 6px">안 하기로</button>` : ''}
            <button type="button" class="tc-move-btn" data-tc-move="${esc(t.task_id)}" aria-label="${esc(t.title)} 상태 바꾸기">상태 바꾸기</button>
          </span>
        </div>
      </div>
    `;
  }

  function renderTasksView(el) {
    const prevMode = state._lastTaskMode || state.taskViewMode || 'kanban';
    const curMode = state.taskViewMode || 'kanban';
    const changedMode = prevMode !== curMode;
    state._lastTaskMode = curMode;
    renderPreservingScroll(el, () => {
    state.selectedTasks = state.selectedTasks || new Set();
    state.kanbanCollapsedCols = state.kanbanCollapsedCols || new Set();
    state.taskFacets = Object.assign(tasksEmptyFacets(), state.taskFacets || {});
    const prefs = loadTaskBoardPrefs();
    const f = state.taskFacets;
    const nowMs = Date.now();
    const pid = activeProjectIdFallback();

    const allProjectCountable = (state.tasks || []).filter(tasksIsCountable);
    const searchQuery = String(state.search || '').trim();
    const hasSearch = searchQuery.length > 0;
    const rawBaseTasks = state.tasks.filter(t => matchSearch(t.task_id, t.title, t.assignee_id, t.assignee_person_id, t.assignee_person, t.assignee_name, t.area_name, t.branch || t.branch_name));
    const countableBase = rawBaseTasks.filter(tasksIsCountable);
    const activeIds = tasksNormalizeIdsFacet(f.ids);
    const activeIdsSet = activeIds.length > 0 ? new Set(activeIds) : null;
    const matchesTaskFilters = t => {
      if (activeIdsSet && !activeIdsSet.has(String(t.task_id || '').trim())) return false;
      if (state.milestoneId && String(t.milestone_id || '') !== String(state.milestoneId)) return false;
      if (f.mineOnly && !isTaskAssignedToMe(t)) return false;
      if (f.status && !tasksMatchesStatusFilter(t, f.status)) return false;
      if (f.priority && String(t.priority || 'P1').toUpperCase() !== f.priority) return false;
      if (f.area && (t.area_id || t.area_name || '') !== f.area) return false;
      if (f.assignee && !tasksMatchesAssignee(t, f.assignee)) return false;
      if (!f.assignee && f.host && !tasksMatchesAssignee(t, f.host === '__unassigned__' ? '__unassigned__' : `host:${f.host}`)) return false;
      if (f.late && !tasksIsLate(t, nowMs)) return false;
      if (f.blockedOnly && t.status !== 'blocked' && t.status !== 'failed') return false;
      if (f.withPrOnly && !t.pr_number && !(t.evidence_count > 0)) return false;
      return true;
    };

    const includeCancelledInList = f.status === 'cancelled';
    const hasAnyFilter = Boolean(
      f.status || f.priority || f.area || f.assignee || f.host ||
      state.milestoneId || f.late || f.blockedOnly || f.withPrOnly || f.mineOnly || activeIdsSet
    );
    let tasks = (includeCancelledInList ? rawBaseTasks : countableBase).filter(matchesTaskFilters);
    const cancelledItems = (includeCancelledInList || hasAnyFilter || state.taskViewMode === 'table')
      ? []
      : rawBaseTasks.filter(t => t.status === 'cancelled' && matchesTaskFilters(t));

    const prioRank = p => ({ P0: 0, P1: 1, P2: 2, P3: 3 }[String(p || 'P1').toUpperCase()] ?? 4);
    tasks.sort((a, b) => {
      if (prefs.sort === 'updated') return Number(b.updated_at || 0) - Number(a.updated_at || 0);
      if (prefs.sort === 'due') return Number(a.due_at || 9e15) - Number(b.due_at || 9e15);
      if (prefs.sort === 'attempts') return Number(b.attempt || 0) - Number(a.attempt || 0);
      const blkDiff = Number(b.status === 'blocked' || b.status === 'failed') - Number(a.status === 'blocked' || a.status === 'failed');
      return blkDiff || (prioRank(a.priority) - prioRank(b.priority)) || Number(b.updated_at || 0) - Number(a.updated_at || 0);
    });

    const effectiveAssignee = f.assignee || (f.host ? (f.host === '__unassigned__' ? '__unassigned__' : `host:${f.host}`) : '');
    const activeFacetCount = [f.status, f.priority, f.area, effectiveAssignee, state.milestoneId || '', f.late ? '1' : '', f.blockedOnly ? '1' : '', f.withPrOnly ? '1' : '', f.mineOnly ? '1' : '', activeIds.length > 0 ? '1' : ''].filter(Boolean).length;

    const areaOpts = Array.from(new Map(state.areas.map(a => [a.area_id, a.name || a.area_id])).entries());
    const msOpts = (state.overview && Array.isArray(state.overview.milestones) && state.overview.milestones.length)
      ? state.overview.milestones
      : ((state.wbs && Array.isArray(state.wbs.milestones)) ? state.wbs.milestones : []);
    const humanOpts = typeof getActiveHumanPeople === 'function' ? getActiveHumanPeople(pid) : [];
    const deviceOpts = (state.devices || []).filter(d => d && !isDeviceRevoked(d) && d.host_id);
    const seenHostOptIds = new Set(deviceOpts.map(d => String(d.host_id)));
    countableBase.forEach(t => {
      const hid = String(t.assignee_host || '').trim();
      if (hid && !seenHostOptIds.has(hid)) {
        seenHostOptIds.add(hid);
        deviceOpts.push({ host_id: hid, display_name: tasksHostDisplayName(hid) });
      }
    });
    const knownAssigneeVals = new Set([
      '',
      '__unassigned__',
      ...humanOpts.map(h => h.value),
      ...deviceOpts.map(d => `host:${d.host_id}`)
    ]);
    const bareEffectiveAssignee = effectiveAssignee.replace(/^(human|agent|host):/, '');
    const knownBareIds = new Set([
      ...humanOpts.map(h => String(h.person_id || h.value.replace(/^human:/, ''))),
      ...deviceOpts.map(d => String(d.host_id || ''))
    ]);
    const extraAssigneeOpt = (effectiveAssignee && !knownAssigneeVals.has(effectiveAssignee) && !knownBareIds.has(bareEffectiveAssignee))
      ? `<option value="${esc(effectiveAssignee)}" selected>${esc(resolvePeerDisplayName(bareEffectiveAssignee) || '선택된 담당')}</option>`
      : '';
    const assigneeSelectOptionsHtml = [
      `<option value="" ${!effectiveAssignee ? 'selected' : ''}>담당: 전체</option>`,
      `<option value="__unassigned__" ${effectiveAssignee === '__unassigned__' ? 'selected' : ''}>맡은 쪽 없음</option>`,
      extraAssigneeOpt,
      humanOpts.length ? `<optgroup label="사람">${humanOpts.map(h => `<option value="${esc(h.value)}" ${effectiveAssignee === h.value ? 'selected' : ''}>${esc(h.label)}</option>`).join('')}</optgroup>` : '',
      deviceOpts.length ? `<optgroup label="컴퓨터">${deviceOpts.map(d => `<option value="${esc(`host:${d.host_id}`)}" ${effectiveAssignee === `host:${d.host_id}` ? 'selected' : ''}>${esc(tasksHostDisplayName(d.host_id))}</option>`).join('')}</optgroup>` : ''
    ].join('');

    const statusOpts = [
      ['', '상태: 전체'],
      ['queued', '대기'],
      ['running', '하는 중'],
      ['verifying', '검증 기다림'],
      ['verified', '확인 대기'],
      ['blocked', '막힘'],
      ['at_risk', '늦어질 수 있음'],
      ['done', '끝남'],
      ['human_closed', '사람이 끝냄'],
      ['cancelled', '취소됨']
    ];
    const knownStatusVals = new Set(statusOpts.map(([k]) => k));
    const extraStatusOpt = (f.status && !knownStatusVals.has(f.status))
      ? `<option value="${esc(f.status)}" selected>${esc(tasksStatusLabel(f.status))}</option>`
      : '';

    const plnColDefaults = { id: false, assignee: true, area: true, priority: true, status: true, pr: true, due: true };
    const plnCols = (() => {
      try {
        const raw = JSON.parse(localStorage.getItem('pt.tasks.cols') || '{}');
        return Object.assign({}, plnColDefaults, raw && typeof raw === 'object' ? raw : {});
      } catch { return Object.assign({}, plnColDefaults); }
    })();
    const plnVisibleCols = 2 + Object.values(plnCols).filter(Boolean).length;
    let bodyHtml = '';
    if (state.taskViewMode === 'table') {
      bodyHtml = `
        <div class="tbl-wrap tasks-tbl-desktop">
          <table>
            <thead><tr><th style="width:28px"><input type="checkbox" class="tc-chk" id="chkAllTasksTbl" ${tasks.length > 0 && tasks.every(t => state.selectedTasks.has(t.task_id)) ? 'checked' : ''} aria-label="표 전체 선택"></th>${plnCols.id ? '<th>번호</th>' : ''}${plnCols.assignee ? '<th>담당</th>' : ''}${plnCols.area ? '<th>영역</th>' : ''}<th>할일</th>${plnCols.priority ? '<th>중요도</th>' : ''}${plnCols.status ? '<th>상태</th>' : ''}${plnCols.pr ? '<th>PR</th>' : ''}${plnCols.due ? '<th>마감</th>' : ''}</tr></thead>
            <tbody>
              ${tasks.length ? tasks.map(t => `
                <tr data-task-id="${esc(t.task_id)}" data-ref="task:${esc(t.task_id)}" data-nav-row="task:${esc(t.task_id)}" style="cursor:pointer" class="${state.selectedTasks.has(t.task_id) ? 'active-row' : ''}">
                  <td><input type="checkbox" class="tc-chk" data-tc-chk="${esc(t.task_id)}" ${state.selectedTasks.has(t.task_id) ? 'checked' : ''} aria-label="${esc(t.title)} 선택"></td>
                  ${plnCols.id ? `<td class="mono muted">${esc(fmtHumanId(t.task_id, 'task'))}</td>` : ''}
                  ${plnCols.assignee ? `<td><button type="button" class="cir-inline-pick" data-cir-pick="assignee" data-task-id="${esc(t.task_id)}" title="눌러서 담당 바꾸기" aria-haspopup="menu">${tasksAssigneeDisplayHtml(t)}</button></td>` : ''}
                  ${plnCols.area ? `<td>${(t.area_id && t.area_name !== '공용' && t.area_name !== '공통') ? refHtml({ kind: 'area', id: t.area_id, label: t.area_name || t.area_id, cls: 'pt-ref-inline' }) : `<span data-noref="${esc(t.area_name || 'area')}">${esc(t.area_name || '-')}</span>`}</td>` : ''}
                  <td><button type="button" class="tc-title task-title" data-tc-open="${esc(t.task_id)}" style="text-align:left;padding:0;margin:0;background:transparent;border:0;color:inherit;font-weight:700">${esc(t.title)}</button>${tasksIsLate(t, nowMs) ? ` <button type="button" class="badge warn" data-due-pop="${esc(t.task_id)}" aria-haspopup="dialog" title="눌러서 마감 다시 정하기">늦음</button>` : ''}${(() => {
                    const wh = (!isTaskProgressDoneStatus(t.status) && String(t.status || '').toLowerCase() !== 'cancelled') ? tasksFormatWaitingHint(tasksResolveUnresolvedDeps(t)) : null;
                    if (wh) return `<div style="margin-top:2px"><button type="button" class="tc-dep-hint" data-tc-deps="${esc(t.task_id)}" aria-haspopup="dialog" title="${esc(wh.title)} · 눌러서 앞선 일 바꾸기" style="appearance:none;-webkit-appearance:none;background:transparent;border:0;padding:0;margin:0;font-size:11px;font-weight:600;color:var(--amber, var(--soft));cursor:pointer;text-align:left">${esc(wh.text)}</button></div>`;
                    return '';
                  })()}</td>
                  ${plnCols.priority ? `<td><button type="button" class="cir-inline-pick" data-cir-pick="priority" data-task-id="${esc(t.task_id)}" title="눌러서 중요도 바꾸기" aria-haspopup="menu"><span class="badge">${esc(t.priority)}</span></button></td>` : ''}
                  ${plnCols.status ? `<td><button type="button" class="cir-inline-pick" data-cir-pick="status" data-task-id="${esc(t.task_id)}" title="눌러서 상태 바꾸기" aria-haspopup="menu">${statusBadge(t.status)}</button></td>` : ''}
                  ${plnCols.pr ? `<td class="mono tabular-nums">${t.pr_number ? refHtml({ kind: 'pr', id: String(t.pr_number), label: `#${t.pr_number}`, cls: 'pt-ref-inline' }) : '-'}</td>` : ''}
                  ${plnCols.due ? `<td class="mono tabular-nums"><button type="button" class="cir-inline-pick tabular-nums" data-due-pop="${esc(t.task_id)}" aria-haspopup="dialog" title="눌러서 마감 다시 정하기">${esc(tasksFormatDueKo(t.due_at, nowMs) || fmtDate(t.due_at) || '마감 없음')}</button></td>` : ''}
                </tr>
              `).join('') : `<tr><td colspan="${plnVisibleCols}" class="muted" style="text-align:center;padding:24px">조건에 맞는 할일이 없어요.</td></tr>`}
            </tbody>
          </table>
          <form id="tblQuickAddForm" class="pln-quick-add" aria-label="표 아래 빠른 할일 추가">
            <input id="tblQuickAddInp" type="text" placeholder="+ 이 조건으로 새 할일 추가 후 Enter..." autocomplete="off" aria-label="빠른 할일 제목">
            <button type="submit" class="btn xs primary">추가</button>
          </form>
        </div>
        <div class="mob-task-cards">
          ${tasks.length ? tasks.map(t => taskCardHtml(t)).join('') : '<div class="muted" style="text-align:center;padding:20px">조건에 맞는 할일이 없어요.</div>'}
        </div>
      `;
    } else if (state.taskViewMode === 'matrix') {
      if (prefs.groupBy === 'milestone' || prefs.groupBy === 'host') {
        const stCols = [
          { key: 'queued', label: '대기', match: s => s === 'queued' || s === 'requeued' || s === 'assigned' },
          { key: 'running', label: '하는 중', match: s => s === 'dispatched' || s === 'accepted' || s === 'running' },
          { key: 'verifying', label: '검증 기다림', match: s => s === 'verifying' || s === 'verified' },
          { key: 'blocked', label: '막힘', match: s => s === 'blocked' || s === 'failed' },
          { key: 'done', label: '끝남', match: s => isTaskProgressDoneStatus(s) },
        ];
        const rowDefs = prefs.groupBy === 'milestone'
          ? [...msOpts.map(m => ({ id: m.milestone_id, name: m.title || '목표' })), { id: '__none__', name: '목표 없음' }]
          : [...deviceOpts.map(d => ({ id: d.host_id, name: tasksHostDisplayName(d.host_id) })), { id: '__unassigned__', name: '맡은 쪽 없음' }];
        bodyHtml = `
          <div class="swim-wrap">
            <table class="swim-table">
              <thead><tr><th>${prefs.groupBy === 'milestone' ? '목표 \\ 상태' : '컴퓨터 \\ 상태'}</th>${stCols.map(c => `<th>${c.label}</th>`).join('')}</tr></thead>
              <tbody>
                ${rowDefs.map(rd => {
                  const rowItems = tasks.filter(t => prefs.groupBy === 'milestone' ? (t.milestone_id || '__none__') === rd.id : (t.assignee_host || '__unassigned__') === rd.id);
                  const rowCancelled = cancelledItems.filter(t => prefs.groupBy === 'milestone' ? (t.milestone_id || '__none__') === rd.id : (t.assignee_host || '__unassigned__') === rd.id);
                  return `<tr><td class="swim-area-col"><b>${esc(truncText(rd.name, 20))}</b><div class="mono muted tabular-nums" style="font-size:10px">${rowItems.length}건${rowCancelled.length > 0 ? ` · 취소 ${rowCancelled.length}` : ''}</div></td>${stCols.map(c => {
                    const cell = rowItems.filter(t => c.match(t.status));
                    const cancelExtra = c.key === 'done' && rowCancelled.length > 0
                      ? `<div class="muted tabular-nums" style="font-size:10px;margin-top:4px;border-top:1px dashed var(--line);padding-top:4px">취소 ${rowCancelled.length}</div>${rowCancelled.map(taskCardHtml).join('')}`
                      : '';
                    return `<td><div class="swim-cell-stack">${cell.map(taskCardHtml).join('') || (cancelExtra ? '' : '<span class="muted" style="font-size:10px">-</span>')}${cancelExtra}</div></td>`;
                  }).join('')}</tr>`;
                }).join('')}
              </tbody>
            </table>
          </div>
          <div class="mob-swim-list">
            ${rowDefs.map(rd => {
              const rowItems = tasks.filter(t => prefs.groupBy === 'milestone' ? (t.milestone_id || '__none__') === rd.id : (t.assignee_host || '__unassigned__') === rd.id);
              const blkCnt = rowItems.filter(t => t.status === 'blocked' || t.status === 'failed').length;
              const cancelCnt = cancelledItems.filter(t => prefs.groupBy === 'milestone' ? (t.milestone_id || '__none__') === rd.id : (t.assignee_host || '__unassigned__') === rd.id).length;
              return `<details class="mob-swim-acc" ${rowItems.length > 0 ? 'open' : ''}>
                <summary>
                  <span style="min-width:0;overflow:hidden;text-overflow:ellipsis;white-space:nowrap">${esc(rd.name)}</span>
                  <span style="display:inline-flex;gap:5px;flex-shrink:0">
                    ${blkCnt ? `<span class="badge danger tabular-nums">막힘 ${blkCnt}</span>` : ''}
                    ${cancelCnt > 0 ? `<span class="badge tabular-nums">취소 ${cancelCnt}</span>` : ''}
                    <span class="badge tabular-nums">${rowItems.length}건</span>
                  </span>
                </summary>
                <div class="mob-swim-acc-body">${rowItems.length ? rowItems.map(taskCardHtml).join('') : '<div class="muted" style="font-size:12px">배정된 할일이 없어요.</div>'}</div>
              </details>`;
            }).join('')}
          </div>`;
      } else {
        const areaRows = state.areas.length
          ? state.areas.map(a => ({ id: a.area_id, name: a.name || a.area_id }))
          : Array.from(new Set(tasks.map(t => t.area_id || 'etc'))).map(id => ({ id, name: id }));
        const devCols = [
          ...deviceOpts.map(d => ({ id: d.host_id, label: tasksHostDisplayName(d.host_id) })),
          { id: '__unassigned__', label: '맡은 쪽 없음' }
        ];
        bodyHtml = `
          <div class="swim-wrap">
            <table class="swim-table">
              <thead>
                <tr>
                  <th>영역 \\ 컴퓨터</th>
                  ${devCols.map(c => `<th>${esc(c.label)}</th>`).join('')}
                </tr>
              </thead>
              <tbody>
                ${areaRows.map(ar => `
                  <tr>
                    <td class="swim-area-col">${areaColorBadge(ar.name)}<div class="muted tabular-nums" style="font:500 10px var(--mono);margin-top:3px">${tasks.filter(t => (t.area_id || 'etc') === ar.id).length}건</div></td>
                    ${devCols.map(dc => {
                      const cellTasks = tasks.filter(t => {
                        const tArea = t.area_id || 'etc';
                        const tHost = t.assignee_host || '__unassigned__';
                        return tArea === ar.id && tHost === dc.id;
                      });
                      const hasBlocked = cellTasks.some(t => t.status === 'blocked' || t.status === 'failed');
                      return `<td class="${hasBlocked || cellTasks.length >= 3 ? 'swim-cell-overload' : ''}"><div class="swim-cell-stack">${cellTasks.map(taskCardHtml).join('') || '<span class="muted" style="font-size:10px">-</span>'}</div></td>`;
                    }).join('')}
                  </tr>
                `).join('')}
              </tbody>
            </table>
          </div>
          <div class="mob-swim-list">
            ${areaRows.map(ar => {
              const areaItems = tasks.filter(t => (t.area_id || 'etc') === ar.id);
              const blkCnt = areaItems.filter(t => t.status === 'blocked' || t.status === 'failed').length;
              return `<details class="mob-swim-acc" ${areaItems.length > 0 ? 'open' : ''}>
                <summary>
                  <span>${areaColorBadge(ar.name)}</span>
                  <span style="display:inline-flex;gap:5px;flex-shrink:0">
                    ${blkCnt ? `<span class="badge danger tabular-nums">막힘 ${blkCnt}</span>` : ''}
                    <span class="badge tabular-nums">${areaItems.length}건</span>
                  </span>
                </summary>
                <div class="mob-swim-acc-body">${areaItems.length ? areaItems.map(taskCardHtml).join('') : '<div class="muted" style="font-size:12px">배정된 할일이 없어요.</div>'}</div>
              </details>`;
            }).join('')}
          </div>
        `;
      }
    } else {
      const cols = [
        { key: 'queued', short: '대기', label: '대기', match: s => s === 'queued' || s === 'requeued' || s === 'assigned' },
        { key: 'running', short: '하는 중', label: '하는 중', match: s => s === 'dispatched' || s === 'accepted' || s === 'running' },
        { key: 'verifying', short: '검증', label: '검증 기다림', match: s => s === 'verifying' || s === 'verified' },
        { key: 'blocked', short: '막힘', label: '막힘', match: s => s === 'blocked' || s === 'failed' },
        { key: 'done', short: '끝남', label: '끝남', match: s => isTaskProgressDoneStatus(s) }
      ];
      state.kanbanExpandedCols = state.kanbanExpandedCols || new Set();
      const mobColOrder = ['blocked', 'running', 'verifying', 'queued', 'done'];
      const validMobCols = new Set(mobColOrder);
      const mobCols = mobColOrder.map(k => cols.find(c => c.key === k)).filter(Boolean);
      const savedMobCol = (() => {
        try {
          const v = localStorage.getItem('pt.tasks.mobCol') || '';
          return validMobCols.has(v) ? v : '';
        } catch { return ''; }
      })();
      const hasBlockedTask = tasks.some(t => t.status === 'blocked' || t.status === 'failed');
      const activeMobCol = savedMobCol || (hasBlockedTask ? 'blocked' : 'running');
      const mobPillsHtml = `<div class="mob-kanban-pills" id="mobKanbanPills" role="tablist" aria-label="칸반 상태 열 이동">
        ${mobCols.map(c => {
          const cnt = tasks.filter(t => c.match(t.status)).length;
          const isActive = c.key === activeMobCol;
          return `<button type="button" class="mob-kanban-pill ${isActive ? 'active' : ''}" data-mob-kcol="${c.key}" role="tab" aria-selected="${isActive ? 'true' : 'false'}">${c.short} <span class="mono tabular-nums">${cnt}</span>${c.key === 'done' && cancelledItems.length > 0 ? ` <span class="muted tabular-nums">· 취소 ${cancelledItems.length}</span>` : ''}</button>`;
        }).join('')}
      </div>`;
      const queuedOrdered = tasks.filter(t => cols[0].match(t.status)).slice().sort(tasksPickupCompare);
      const queuedReady = queuedOrdered.filter(t => tasksResolveUnresolvedDeps(t).length === 0);
      const queuedWaiting = queuedOrdered.filter(t => tasksResolveUnresolvedDeps(t).length > 0);
      const waitingDepsOpen = Boolean(state.kanbanWaitingDepsOpen);
      const colDot = { queued: '', running: 'ok pulse', verifying: 'cyan', blocked: 'danger', done: 'ok' };
      const doneCutoffMs = nowMs - 7 * 86400000;
      const getTaskDoneAt = t => Number(t.completed_at || t.closed_at || t.updated_at || t.created_at || 0);
      bodyHtml = `${mobPillsHtml}<div class="kanban-cols-5" id="kanbanColsWrap" data-mob-active-col="${esc(activeMobCol)}" style="${prefs.hideEmpty ? 'display:flex;gap:10px;align-items:stretch' : ''}">${cols.map(c => {
        const items = c.key === 'queued' ? queuedOrdered : tasks.filter(t => c.match(t.status));
        const hasVisibleCancelled = c.key === 'done' && cancelledItems.length > 0;
        const limit = Number(prefs.wip[c.key] || 0);
        const overWip = limit > 0 && items.length > limit;
        const autoCollapsed = prefs.hideEmpty && items.length === 0 && !hasVisibleCancelled && !state.kanbanExpandedCols.has(c.key);
        const isCollapsed = state.kanbanCollapsedCols.has(c.key) || autoCollapsed;
        let visibleItems = c.key === 'queued' ? queuedReady : items;
        let olderDoneCount = 0;
        if (c.key === 'done' && !hasSearch) {
          const older = items.filter(t => getTaskDoneAt(t) < doneCutoffMs);
          olderDoneCount = older.length;
          if (!state.kanbanShowAllDone && olderDoneCount > 0) {
            visibleItems = items.filter(t => getTaskDoneAt(t) >= doneCutoffMs);
          }
        }
        const queuedWaitingHtml = (c.key === 'queued' && queuedWaiting.length > 0) ? `
          <div class="kanban-waiting-group" style="margin-top:6px;padding-top:6px;border-top:1px dashed var(--border-2);display:flex;flex-direction:column;gap:6px">
            <button type="button" class="btn xs ghost tabular-nums" data-toggle-waiting-deps="${waitingDepsOpen ? '0' : '1'}" aria-expanded="${waitingDepsOpen ? 'true' : 'false'}" aria-controls="queuedWaitingList" style="width:100%;justify-content:space-between;color:var(--soft);font-weight:700">
              <span>${waitingDepsOpen ? '▾' : '▸'} 앞선 일을 기다려요 ${queuedWaiting.length}</span>
            </button>
            <div id="queuedWaitingList" style="display:${waitingDepsOpen ? 'flex' : 'none'};flex-direction:column;gap:8px">
              ${waitingDepsOpen ? queuedWaiting.map(t => taskCardHtml(t)).join('') : ''}
            </div>
          </div>` : '';
        return `
          <div class="kanban-col ${overWip ? 'wip-exceeded' : ''} ${isCollapsed ? 'collapsed-col' : ''}" data-drop-col="${c.key}" style="${prefs.hideEmpty && !isCollapsed ? 'flex:1;min-width:190px' : ''}">
            <div class="kanban-col-head">
              <span style="display:inline-flex;align-items:center;gap:6px;min-width:0">
                <button type="button" class="btn xs ghost" data-col-collapse="${c.key}" title="열 접기/펼치기" aria-label="${c.label} 열 접기" style="width:18px;padding:0">${isCollapsed ? '▸' : '▾'}</button>
                <span class="dot ${colDot[c.key] || ''}" aria-hidden="true"></span>
                <span>${c.label}</span>
              </span>
              <span style="display:inline-flex;align-items:center;gap:4px">
                <button type="button" class="kanban-wip-pill tabular-nums ${overWip ? 'over' : ''}" data-edit-wip="${c.key}" title="눌러서 동시 한도 바꾸기 (현재 ${items.length}${limit > 0 ? '/' + limit : ''})">${items.length}${limit > 0 ? `/${limit}` : ''}${overWip ? ' !' : ''}</button>
                ${hasVisibleCancelled ? `<span class="badge tabular-nums" title="취소된 할일은 전체 수에서 빠집니다">취소 ${cancelledItems.length}</span>` : ''}
                ${c.key === 'queued'
                  ? `<button type="button" class="mob-col-qadd-btn" id="btnMobQuickAddToggle" aria-expanded="${state.mobQuickAddOpen ? 'true' : 'false'}" aria-label="빠른 할일 추가 토글">+</button>`
                  : `<button type="button" class="mob-col-qadd-btn" data-col-add-task="${c.key}" aria-label="${c.short} 할일 추가">+</button>`}
              </span>
            </div>
            <div class="kanban-col-body">
              ${c.key === 'queued' && queuedReady.length > 0 ? `<div class="muted" style="font-size:11px;padding:0 2px 4px">위에서부터 에이전트가 가져가요 · 끌거나 ↑↓로 바꾸기</div>` : ''}
              ${visibleItems.length ? (c.key === 'queued' ? visibleItems.map((t, i) => taskCardHtml(t, { pickupIndex: i, pickupTotal: visibleItems.length })).join('') : visibleItems.map(t => taskCardHtml(t)).join('')) : ((hasVisibleCancelled || olderDoneCount > 0 || (c.key === 'queued' && queuedWaiting.length > 0)) ? '' : `
                <div class="kanban-empty-col">
                  <span>항목 없음</span>
                  <button type="button" class="btn sm" data-col-add-task="${c.key}" style="width:100%">+ 이 상태에 할일 추가</button>
                </div>`)}
              ${queuedWaitingHtml}
              ${c.key === 'done' && olderDoneCount > 0 ? (state.kanbanShowAllDone
                ? `<button type="button" class="btn xs ghost" data-toggle-old-done="0" style="width:100%;margin-top:4px;color:var(--soft)">이전 끝난 할일 접기</button>`
                : `<button type="button" class="btn xs ghost" data-toggle-old-done="1" style="width:100%;margin-top:4px;color:var(--soft)">이전 끝난 할일 ${olderDoneCount}개 더 보기</button>`) : ''}
              ${hasVisibleCancelled ? `<div class="muted tabular-nums" style="font-size:11px;margin-top:6px;padding-top:6px;border-top:1px dashed var(--line)">취소 ${cancelledItems.length}</div>${cancelledItems.map(t => taskCardHtml(t)).join('')}` : ''}
              ${c.key === 'queued' ? `
                <form class="kanban-quick-add ${state.mobQuickAddOpen ? '' : 'mob-qadd-hidden'}" id="kanbanQuickAddForm">
                  <input id="kanbanQuickAddInp" type="text" placeholder="+ 새 할일 추가..." autocomplete="off">
                  <button type="submit" class="btn xs primary" aria-label="빠른 할일 추가">+</button>
                </form>
              ` : ''}
            </div>
          </div>`;
      }).join('')}</div>`;
    }

    const selCount = state.selectedTasks.size;
    const bulkMsList = msOpts;
    const bulkBarHtml = selCount > 0 ? `
      <div style="display:flex;justify-content:center">
        <div class="bulk-float-bar pln-bulk-bar" role="region" aria-label="선택한 할일 한꺼번에 바꾸기">
          <span class="mono tabular-nums">${selCount}건 선택됨</span>
          <button type="button" class="btn xs" data-bulk-st="queued">→ 대기</button>
          <button type="button" class="btn xs cyan" data-bulk-st="running">→ 하는 중</button>
          <button type="button" class="btn xs emerald" data-bulk-st="done">→ 끝남</button>
          <button type="button" class="btn xs danger" data-bulk-st="blocked">→ 막힘</button>
          <span class="pln-bulk-sep" aria-hidden="true"></span>
          <select id="selBulkPriority" class="pln-bulk-sel" aria-label="중요도 한꺼번에 바꾸기"><option value="">중요도…</option><option value="P0">P0 꼭 확인</option><option value="P1">P1 높음</option><option value="P2">P2 보통</option></select>
          <select id="selBulkAssignee" class="pln-bulk-sel" aria-label="담당 한꺼번에 바꾸기"><option value="__none__">담당…</option>${buildAssigneeSelectOptionsHtml(pid, '', { unassignedLabel: '맡은 쪽 없음' })}</select>
          <select id="selBulkMilestone" class="pln-bulk-sel" aria-label="목표 한꺼번에 옮기기"><option value="__none__">목표…</option><option value="">목표 없음</option>${bulkMsList.map(m => `<option value="${esc(m.milestone_id)}">${esc(truncText(m.title || '목표', 20))}</option>`).join('')}</select>
          <select id="selBulkDue" class="pln-bulk-sel" aria-label="마감 한꺼번에 바꾸기"><option value="">마감…</option><option value="tomorrow">내일</option><option value="next_monday">다음 월요일</option><option value="none">없음</option></select>
          <button type="button" class="btn xs ghost" id="btnBulkClear" style="color:inherit">선택 해제 (Esc)</button>
        </div>
      </div>` : '';

    const emptyBoxHtml = (() => {
      if (tasks.length > 0) return '';
      if (hasSearch || hasAnyFilter) {
        const emptyTitle = hasSearch
          ? `'${searchQuery}'${tasksSubjectParticle(searchQuery)} 들어간 할일이 없어요.`
          : '조건에 맞는 할일이 없어요.';
        const emptyHint = allProjectCountable.length > 0
          ? `할일 ${allProjectCountable.length}개에서 찾았어요.`
          : '검색어나 필터를 지우면 전체 할일을 볼 수 있어요.';
        return `
          <div class="empty-state-box" role="status">
            <b>${esc(emptyTitle)}</b>
            <span>${esc(emptyHint)}</span>
            <div class="empty-state-acts">
              <button type="button" class="btn sm primary" data-empty-act="clear-search-and-facets">검색/필터 지우기</button>
              <button type="button" class="btn sm" data-empty-act="new-task">+ 새 할일</button>
            </div>
          </div>`;
      }
      return renderEmptyCoachingBox({
        title: '아직 등록된 할일이 없어요',
        hint: '첫 할일을 만들면 연결된 컴퓨터가 받아서 바로 시작해요.',
        ctaAttr: 'data-empty-act="new-task"',
        ctaLabel: '+ 새 할일 만들기',
        guideTab: 'quickstart'
      });
    })();

    el.innerHTML = `
      <div class="tasks-view-root ${state.mobTaskSelectMode ? 'mob-select-mode' : ''}" style="display:flex;flex-direction:column;gap:6px;min-width:0">
      <div class="toolbar tasks-toolbar">
        <div class="toolbar-left mob-scroll-strip">
          <div class="seg-pill" id="taskModeSwitch">
            <button type="button" data-tmode="kanban" class="${state.taskViewMode === 'kanban' ? 'active' : ''}">칸반</button>
            <button type="button" data-tmode="matrix" class="${state.taskViewMode === 'matrix' ? 'active' : ''}">스윔레인</button>
            <button type="button" data-tmode="table" class="${state.taskViewMode === 'table' ? 'active' : ''}">표</button>
          </div>
          <button type="button" class="btn sm mob-task-filter-btn ${activeFacetCount > 0 ? 'primary' : ''}" id="btnMobTaskFilter">거르기${activeFacetCount > 0 ? ` (${activeFacetCount})` : ''}</button>
          <button type="button" class="btn sm mob-only ${state.mobTaskSelectMode ? 'primary' : ''}" id="btnMobTaskSelect" aria-pressed="${state.mobTaskSelectMode ? 'true' : 'false'}">선택</button>
          ${state.taskViewMode === 'matrix' ? `
            <select id="selMatrixGroup" class="btn sm" aria-label="스윔레인 묶는 기준">
              <option value="area" ${prefs.groupBy === 'area' ? 'selected' : ''}>묶기: 영역 × 컴퓨터</option>
              <option value="milestone" ${prefs.groupBy === 'milestone' ? 'selected' : ''}>묶기: 목표 × 상태</option>
              <option value="host" ${prefs.groupBy === 'host' ? 'selected' : ''}>묶기: 컴퓨터 × 상태</option>
            </select>
          ` : ''}
          ${state.taskViewMode === 'table' ? `<button type="button" class="btn xs" id="btnTaskCols" aria-haspopup="menu" title="보일 열 고르기">열 고르기 ▾</button>` : ''}
        </div>
        <div class="toolbar-right mob-scroll-strip">
          <button type="button" class="btn xs ${prefs.compact ? 'primary' : ''}" id="btnTaskCompact" aria-pressed="${prefs.compact ? 'true' : 'false'}">좁게 보기</button>
          ${state.taskViewMode === 'kanban' ? `<button type="button" class="btn xs ${prefs.hideEmpty ? 'primary' : ''}" id="btnHideEmptyCols" aria-pressed="${prefs.hideEmpty ? 'true' : 'false'}">빈 열 접기</button>` : ''}
          <select id="selTaskSort" class="btn sm" aria-label="할일 정렬">
            <option value="priority" ${prefs.sort === 'priority' ? 'selected' : ''}>정렬: 막힘·중요도</option>
            <option value="updated" ${prefs.sort === 'updated' ? 'selected' : ''}>정렬: 최근 바뀜</option>
            <option value="due" ${prefs.sort === 'due' ? 'selected' : ''}>정렬: 마감 빠른 순</option>
            <option value="attempts" ${prefs.sort === 'attempts' ? 'selected' : ''}>정렬: 시도 횟수</option>
          </select>
          <button class="btn sm primary" id="btnAddTaskBoard">+ 할일 추가</button>
        </div>
      </div>

      <div class="task-facet-bar tasks-single-filter-row" role="region" aria-label="할일 거르기">
        <div class="task-facet-group">
          <select id="facetStatus" class="btn xs" aria-label="상태 거르기">
            ${statusOpts.map(([val, lbl]) => `<option value="${esc(val)}" ${f.status === val ? 'selected' : ''}>${esc(lbl)}</option>`).join('')}
            ${extraStatusOpt}
          </select>
          <select id="facetAssignee" class="btn xs" aria-label="담당 거르기">
            ${assigneeSelectOptionsHtml}
          </select>
          <select id="facetMilestone" class="btn xs" aria-label="목표 거르기">
            <option value="">목표: 전체</option>
            ${msOpts.map(m => `<option value="${esc(m.milestone_id)}" ${String(state.milestoneId || '') === String(m.milestone_id) ? 'selected' : ''}>${esc(truncText(m.title || '목표', 24))}</option>`).join('')}
          </select>
          <select id="facetArea" class="btn xs" aria-label="영역 거르기">
            <option value="">영역: 전체</option>
            ${areaOpts.map(([id, nm]) => `<option value="${esc(id)}" ${f.area === id ? 'selected' : ''}>${esc(nm)}</option>`).join('')}
          </select>
          <button type="button" class="pf-pill ${f.late ? 'active' : ''}" id="btnFacetLate" aria-pressed="${f.late ? 'true' : 'false'}">늦음</button>
          ${activeIds.length > 0 ? `<button type="button" class="pf-pill active tabular-nums" id="btnClearTaskIds" title="선택된 할일 거르기 해제" aria-label="선택된 할일 ${activeIds.length}개 거르기 해제">선택된 할일 ${activeIds.length}개 <span aria-hidden="true">×</span></button>` : ''}
        </div>
        <div class="task-facet-group">
          <span class="mono muted tabular-nums" style="font-size:11px">${tasks.length}/${countableBase.length}개</span>
          ${activeFacetCount > 0 ? `<button type="button" class="btn xs danger-outline" id="btnClearTaskFacets">초기화 (${activeFacetCount})</button>` : ''}
        </div>
      </div>

      ${emptyBoxHtml}

      ${bodyHtml}
      ${bulkBarHtml}
      </div>
    `;

    el.querySelector('#btnMobTaskSelect')?.addEventListener('click', () => {
      state.mobTaskSelectMode = !state.mobTaskSelectMode;
      if (!state.mobTaskSelectMode) state.selectedTasks.clear();
      renderTasksView(el);
    });

    el.querySelector('#btnMobQuickAddToggle')?.addEventListener('click', e => {
      e.stopPropagation();
      state.mobQuickAddOpen = !state.mobQuickAddOpen;
      renderTasksView(el);
      if (state.mobQuickAddOpen) {
        requestAnimationFrame(() => el.querySelector('#kanbanQuickAddInp')?.focus());
      }
    });

    el.querySelector('[data-empty-act="clear-search-and-facets"]')?.addEventListener('click', () => {
      tasksClearSearchInputUi();
      state.taskFacets = tasksEmptyFacets();
      state.milestoneId = '';
      syncUrlHashState({ mode: 'replace' });
      renderTasksView(el);
    });
    el.querySelector('[data-empty-act="clear-task-facets"]')?.addEventListener('click', () => {
      el.querySelector('#btnClearTaskFacets')?.click();
    });
    el.querySelectorAll('#taskModeSwitch button').forEach(b => b.addEventListener('click', () => {
      state.taskViewMode = b.dataset.tmode;
      renderTasksView(el);
    }));
    el.querySelector('#selMatrixGroup')?.addEventListener('change', e => {
      try { localStorage.setItem('pt.matrix.group', e.target.value); } catch {}
      renderTasksView(el);
    });
    el.querySelector('#selTaskSort')?.addEventListener('change', e => {
      try { localStorage.setItem('pt.tasks.sort', e.target.value); } catch {}
      renderTasksView(el);
    });
    el.querySelector('#btnTaskCompact')?.addEventListener('click', () => {
      try { localStorage.setItem('pt.tasks.compact', prefs.compact ? '0' : '1'); } catch {}
      renderTasksView(el);
    });
    el.querySelector('#btnHideEmptyCols')?.addEventListener('click', () => {
      try { localStorage.setItem('pt.kanban.hideEmpty', prefs.hideEmpty ? '0' : '1'); } catch {}
      renderTasksView(el);
    });
    el.querySelector('#facetStatus')?.addEventListener('change', e => {
      f.status = e.target.value;
      f.blockedOnly = false;
      syncUrlHashState({ mode: 'replace' });
      renderTasksView(el);
    });
    el.querySelector('#facetAssignee')?.addEventListener('change', e => {
      const val = e.target.value;
      f.assignee = val;
      f.host = '';
      f.mineOnly = false;
      syncUrlHashState({ mode: 'replace' });
      renderTasksView(el);
    });
    el.querySelector('#facetMilestone')?.addEventListener('change', e => {
      state.milestoneId = e.target.value;
      syncUrlHashState({ mode: 'replace' });
      renderTasksView(el);
    });
    el.querySelector('#facetArea')?.addEventListener('change', e => {
      f.area = e.target.value;
      syncUrlHashState({ mode: 'replace' });
      renderTasksView(el);
    });
    el.querySelector('#btnFacetLate')?.addEventListener('click', () => {
      f.late = !f.late;
      syncUrlHashState({ mode: 'replace' });
      renderTasksView(el);
    });
    el.querySelector('#btnClearTaskIds')?.addEventListener('click', () => {
      f.ids = [];
      syncUrlHashState({ mode: 'replace' });
      renderTasksView(el);
    });
    el.querySelector('#btnClearTaskFacets')?.addEventListener('click', () => {
      state.taskFacets = tasksEmptyFacets();
      state.milestoneId = '';
      syncUrlHashState({ mode: 'replace' });
      renderTasksView(el);
    });
    el.querySelector('#btnAddTaskBoard').addEventListener('click', () => openAddTaskModal(null));

    // 모바일 거르기 시트 (단일 줄 거르기 모델과 동일: 상태, 담당, 목표, 영역, 늦음)
    el.querySelector('#btnMobTaskFilter')?.addEventListener('click', () => {
      const draft = { ...f, assignee: effectiveAssignee, milestoneId: state.milestoneId || '', sort: prefs.sort, compact: prefs.compact, hideEmpty: prefs.hideEmpty, groupBy: prefs.groupBy };
      const stList = ['', 'queued', 'running', 'verifying', 'verified', 'blocked', 'at_risk', 'done', 'human_closed', 'cancelled'];
      const sortList = [
        ['priority', '막힘·중요도'],
        ['updated', '최근 바뀜'],
        ['due', '마감 빠른 순'],
        ['attempts', '시도 횟수']
      ];
      const renderChips = () => `
        <div class="insp-sec">
          <h4>상태</h4>
          <div style="display:flex;gap:6px;flex-wrap:wrap">
            ${stList.map(st => `<button type="button" class="pf-pill ${draft.status === st ? 'active' : ''}" data-mf-st="${st}">${st ? esc(tasksStatusLabel(st)) : '전체'}</button>`).join('')}
          </div>
        </div>
        <div class="insp-sec">
          <h4>담당 (사람 · 컴퓨터)</h4>
          <div style="display:flex;gap:6px;flex-wrap:wrap">
            <button type="button" class="pf-pill ${!draft.assignee ? 'active' : ''}" data-mf-assignee="">전체</button>
            <button type="button" class="pf-pill ${draft.assignee === '__unassigned__' ? 'active' : ''}" data-mf-assignee="__unassigned__">맡은 쪽 없음</button>
            ${humanOpts.map(h => `<button type="button" class="pf-pill ${draft.assignee === h.value ? 'active' : ''}" data-mf-assignee="${esc(h.value)}">${esc(h.label)}</button>`).join('')}
            ${deviceOpts.map(d => `<button type="button" class="pf-pill ${draft.assignee === `host:${d.host_id}` ? 'active' : ''}" data-mf-assignee="${esc(`host:${d.host_id}`)}">${esc(tasksHostDisplayName(d.host_id))}</button>`).join('')}
          </div>
        </div>
        <div class="insp-sec">
          <h4>목표</h4>
          <div style="display:flex;gap:6px;flex-wrap:wrap">
            <button type="button" class="pf-pill ${!draft.milestoneId ? 'active' : ''}" data-mf-ms="">전체</button>
            ${msOpts.map(m => `<button type="button" class="pf-pill ${String(draft.milestoneId) === String(m.milestone_id) ? 'active' : ''}" data-mf-ms="${esc(m.milestone_id)}">${esc(truncText(m.title || '목표', 20))}</button>`).join('')}
          </div>
        </div>
        <div class="insp-sec">
          <h4>영역</h4>
          <div style="display:flex;gap:6px;flex-wrap:wrap">
            <button type="button" class="pf-pill ${!draft.area ? 'active' : ''}" data-mf-area="">전체</button>
            ${areaOpts.map(([id, nm]) => `<button type="button" class="pf-pill ${draft.area === id ? 'active' : ''}" data-mf-area="${esc(id)}">${esc(nm)}</button>`).join('')}
          </div>
        </div>
        <div class="insp-sec">
          <h4>정렬 &amp; 보기</h4>
          <div style="display:flex;gap:6px;flex-wrap:wrap">
            ${sortList.map(([k, lbl]) => `<button type="button" class="pf-pill ${draft.sort === k ? 'active' : ''}" data-mf-sort="${k}">${lbl}</button>`).join('')}
          </div>
          <div style="display:flex;gap:6px;flex-wrap:wrap;margin-top:6px">
            <button type="button" class="pf-pill ${draft.late ? 'active' : ''}" id="mfLate">늦음만</button>
            <button type="button" class="pf-pill ${draft.compact ? 'active' : ''}" id="mfCompact">좁게 보기</button>
            <button type="button" class="pf-pill ${draft.hideEmpty ? 'active' : ''}" id="mfHideEmpty">빈 열 접기</button>
          </div>
        </div>
      `;
      const footHtml = `<button type="button" class="btn" id="btnMobFacetReset">초기화</button><button type="button" class="btn primary" id="btnMobFacetApply">적용</button>`;
      const bindSheet = (body, foot) => {
        const refreshBody = () => { body.innerHTML = renderChips(); wireBody(); };
        const wireBody = () => {
          body.querySelectorAll('[data-mf-st]').forEach(b => b.addEventListener('click', () => { draft.status = b.dataset.mfSt; refreshBody(); }));
          body.querySelectorAll('[data-mf-assignee]').forEach(b => b.addEventListener('click', () => { draft.assignee = b.dataset.mfAssignee; refreshBody(); }));
          body.querySelectorAll('[data-mf-ms]').forEach(b => b.addEventListener('click', () => { draft.milestoneId = b.dataset.mfMs; refreshBody(); }));
          body.querySelectorAll('[data-mf-area]').forEach(b => b.addEventListener('click', () => { draft.area = b.dataset.mfArea; refreshBody(); }));
          body.querySelectorAll('[data-mf-sort]').forEach(b => b.addEventListener('click', () => { draft.sort = b.dataset.mfSort; refreshBody(); }));
          body.querySelector('#mfLate')?.addEventListener('click', () => { draft.late = !draft.late; refreshBody(); });
          body.querySelector('#mfCompact')?.addEventListener('click', () => { draft.compact = !draft.compact; refreshBody(); });
          body.querySelector('#mfHideEmpty')?.addEventListener('click', () => { draft.hideEmpty = !draft.hideEmpty; refreshBody(); });
        };
        wireBody();
        foot.querySelector('#btnMobFacetReset')?.addEventListener('click', () => {
          state.taskFacets = tasksEmptyFacets();
          state.milestoneId = '';
          try {
            localStorage.setItem('pt.tasks.sort', 'priority');
            localStorage.setItem('pt.tasks.compact', '0');
            localStorage.setItem('pt.kanban.hideEmpty', '0');
          } catch {}
          syncUrlHashState({ mode: 'replace' });
          closeMobActionSheet();
          renderTasksView(el);
        });
        foot.querySelector('#btnMobFacetApply')?.addEventListener('click', () => {
          state.taskFacets = {
            ...tasksEmptyFacets(),
            status: draft.status,
            priority: draft.priority || '',
            area: draft.area || '',
            assignee: draft.assignee || '',
            late: Boolean(draft.late),
            ids: tasksNormalizeIdsFacet(draft.ids)
          };
          state.milestoneId = draft.milestoneId || '';
          try {
            localStorage.setItem('pt.tasks.sort', draft.sort);
            localStorage.setItem('pt.tasks.compact', draft.compact ? '1' : '0');
            localStorage.setItem('pt.kanban.hideEmpty', draft.hideEmpty ? '1' : '0');
          } catch {}
          syncUrlHashState({ mode: 'replace' });
          closeMobActionSheet();
          renderTasksView(el);
        });
      };
      openMobActionSheet('할일 거르기 · 정렬 · 보기', renderChips(), footHtml, bindSheet);
    });

    // R05-02: 칸반 모바일 상태 점프 필 & 스크롤 동기화 + 급한 칸 기본 선택([2-06])
    const kanbanWrap = el.querySelector('#kanbanColsWrap');
    const kanbanPills = el.querySelectorAll('#mobKanbanPills [data-mob-kcol]');
    if (kanbanWrap && kanbanPills.length) {
      const saveMobCol = key => {
        try { if (key) localStorage.setItem('pt.tasks.mobCol', key); } catch {}
      };
      const initMobCol = kanbanWrap.dataset.mobActiveCol || '';
      if (isMobileViewport() && initMobCol && state._lastScrolledMobCol !== initMobCol) {
        const initColEl = kanbanWrap.querySelector(`.kanban-col[data-drop-col="${initMobCol}"]`);
        if (initColEl) {
          requestAnimationFrame(() => {
            const left = Math.max(0, initColEl.offsetLeft - Math.max(0, (kanbanWrap.clientWidth - initColEl.offsetWidth) / 2));
            kanbanWrap.scrollLeft = left;
          });
          state._lastScrolledMobCol = initMobCol;
        }
      }
      let mobScrollSaveTimer = null;
      kanbanPills.forEach(pill => pill.addEventListener('click', () => {
        const key = pill.dataset.mobKcol;
        saveMobCol(key);
        state._lastScrolledMobCol = key;
        const col = kanbanWrap.querySelector(`.kanban-col[data-drop-col="${key}"]`);
        if (col) col.scrollIntoView({ behavior: 'smooth', inline: 'center', block: 'nearest' });
        kanbanPills.forEach(p => {
          const on = p === pill;
          p.classList.toggle('active', on);
          p.setAttribute('aria-selected', on ? 'true' : 'false');
        });
      }));
      kanbanWrap.addEventListener('scroll', () => {
        if (!isMobileViewport()) return;
        const colsEls = Array.from(kanbanWrap.querySelectorAll('.kanban-col[data-drop-col]'));
        if (!colsEls.length) return;
        const center = kanbanWrap.scrollLeft + kanbanWrap.clientWidth / 2;
        let bestKey = colsEls[0].dataset.dropCol, bestDist = Infinity;
        colsEls.forEach(col => {
          const cMid = col.offsetLeft + col.offsetWidth / 2;
          const dist = Math.abs(cMid - center);
          if (dist < bestDist) { bestDist = dist; bestKey = col.dataset.dropCol; }
        });
        kanbanPills.forEach(p => {
          const on = p.dataset.mobKcol === bestKey;
          p.classList.toggle('active', on);
          p.setAttribute('aria-selected', on ? 'true' : 'false');
        });
        clearTimeout(mobScrollSaveTimer);
        mobScrollSaveTimer = setTimeout(() => {
          state._lastScrolledMobCol = bestKey;
          saveMobCol(bestKey);
        }, 180);
      }, { passive: true });
    }

    el.querySelectorAll('[data-toggle-waiting-deps]').forEach(b => b.addEventListener('click', e => {
      e.preventDefault();
      e.stopPropagation();
      state.kanbanWaitingDepsOpen = b.dataset.toggleWaitingDeps === '1';
      renderTasksView(el);
    }));
    el.querySelectorAll('[data-tc-deps]').forEach(b => b.addEventListener('click', e => {
      e.preventDefault();
      e.stopPropagation();
      const tid = b.dataset.tcDeps;
      const tk = (state.tasks || []).find(x => x && x.task_id === tid);
      if (tk) openTaskDepsPicker(b, tk);
    }));
    el.querySelectorAll('[data-toggle-old-done]').forEach(b => b.addEventListener('click', e => {
      e.preventDefault();
      e.stopPropagation();
      state.kanbanShowAllDone = b.dataset.toggleOldDone === '1';
      renderTasksView(el);
    }));

    el.querySelectorAll('[data-tc-open]').forEach(b => b.addEventListener('click', e => {
      e.preventDefault();
      e.stopPropagation();
      const tid = b.dataset.tcOpen;
      if (tid) openRef({ kind: 'task', id: tid });
    }));

    // R05-10: 빈 칸반 열 1탭 추가 버튼
    el.querySelectorAll('[data-col-add-task]').forEach(b => b.addEventListener('click', e => {
      e.stopPropagation();
      openAddTaskModal(null);
    }));

    // R05-03: 터치 상태 이동 시트 트리거
    el.querySelectorAll('[data-tc-move]').forEach(b => b.addEventListener('click', e => {
      e.stopPropagation();
      openMobTaskMoveSheet(b.dataset.tcMove);
    }));

    // UXI-R04 (#56): 차단 카드 → 인스펙터 타임라인 즉시 열기
    el.querySelectorAll('[data-tc-blockreason]').forEach(b => b.addEventListener('click', e => {
      e.preventDefault();
      e.stopPropagation();
      const tid = b.dataset.tcBlockreason;
      if (tid) openRef({ kind: 'task', id: tid }, { taskOpts: { focusTimeline: true } });
    }));

    // R05-04: 모바일 과제 카드 가로 스와이프 (오른쪽 -> 이동 시트 / 왼쪽 -> 인스펙터 시트; 칸반 열 가로 스크롤과 공존)
    el.querySelectorAll('.task-card[data-task-id]').forEach(card => {
      if (card.closest('.kanban-cols, .kanban-cols-5')) return;
      let sx = 0, sy = 0, dx = 0, locked = null;
      card.addEventListener('touchstart', ev => {
        if (!isMobileViewport() || !ev.touches || ev.touches.length !== 1) return;
        sx = ev.touches[0].clientX; sy = ev.touches[0].clientY; dx = 0; locked = null;
      }, { passive: true });
      card.addEventListener('touchmove', ev => {
        if (!isMobileViewport() || !ev.touches || ev.touches.length !== 1) return;
        const mx = ev.touches[0].clientX - sx;
        const my = ev.touches[0].clientY - sy;
        if (!locked && Math.hypot(mx, my) > 10) {
          locked = Math.abs(mx) > Math.abs(my) * 1.4 ? 'h' : 'v';
        }
        if (locked === 'h') {
          dx = mx;
          const clamped = Math.max(-64, Math.min(64, mx * 0.55));
          card.style.transform = `translateX(${clamped}px)`;
        }
      }, { passive: true });
      card.addEventListener('touchend', () => {
        if (locked !== 'h') return;
        card.style.transform = '';
        const tid = card.dataset.taskId;
        if (dx > 72 && tid) {
          openMobTaskMoveSheet(tid);
        } else if (dx < -72 && tid) {
          openRef({ kind: 'task', id: tid });
        }
        locked = null; dx = 0;
      }, { passive: true });
      card.addEventListener('touchcancel', () => {
        card.style.transform = '';
        locked = null;
        dx = 0;
      }, { passive: true });
    });

    // 열 접기 & WIP 한도 편집 (hideEmpty 활성 시에도 수동 펼치기 가능)
    el.querySelectorAll('[data-col-collapse]').forEach(b => b.addEventListener('click', e => {
      e.stopPropagation();
      const k = b.dataset.colCollapse;
      state.kanbanExpandedCols = state.kanbanExpandedCols || new Set();
      const colEl = b.closest('.kanban-col');
      const currentlyCollapsed = Boolean(colEl && colEl.classList.contains('collapsed-col'));
      if (currentlyCollapsed) {
        state.kanbanCollapsedCols.delete(k);
        state.kanbanExpandedCols.add(k);
      } else {
        state.kanbanCollapsedCols.add(k);
        state.kanbanExpandedCols.delete(k);
      }
      renderTasksView(el);
    }));
    el.querySelectorAll('[data-edit-wip]').forEach(b => b.addEventListener('click', e => {
      e.stopPropagation();
      const colKey = b.dataset.editWip;
      const cur = Number(prefs.wip[colKey] || 0);
      const body = `<div class="f-group"><label class="f-label" for="wipLimInp">${esc(tasksStatusLabel(colKey))} 열 동시 한도 (0 = 제한 없음)</label><input id="wipLimInp" class="f-input" type="number" min="0" max="99" value="${cur}"></div>`;
      openModal('동시 할일 한도 설정', body, async () => {
        const val = Math.max(0, Math.min(99, Number(document.getElementById('wipLimInp')?.value || 0)));
        const nextWip = { ...prefs.wip, [colKey]: val };
        try { localStorage.setItem('pt.kanban.wip', JSON.stringify(nextWip)); } catch {}
        closeModal();
        renderTasksView(el);
        toast(`${tasksStatusLabel(colKey)} 동시 한도: ${val || '제한 없음'}`, 'ok');
      });
    }));

    // 인라인 빠른 과제 추가 (현재 영역 필터 우선, 없으면 "전체" 영역 또는 승인된 영역; 없으면 빈 값으로 보내 서버가 "전체" 자동 생성)
    const resolveQuickAddAreaId = (pid) => {
      const projAreas = (state.areas || []).filter(a => !pid || a.project_id === pid);
      if (f.area && projAreas.some(a => a.area_id === f.area && a.approved_by)) {
        return f.area;
      }
      const allArea = projAreas.find(a => a && a.approved_by && (a.area_id === `${pid}-all` || a.name === '전체'));
      if (allArea && allArea.area_id) return allArea.area_id;
      return projAreas.find(a => a && a.approved_by)?.area_id || '';
    };
    el.querySelector('#kanbanQuickAddInp')?.addEventListener('keydown', ev => {
      const ime = (typeof isImeComposing === "function") ? isImeComposing(ev) : Boolean(ev && (ev.isComposing || ev.keyCode === 229 || ev.which === 229));
      if (ime && ev.key === 'Enter') ev.preventDefault();
    });
    el.querySelector('#kanbanQuickAddForm')?.addEventListener('submit', async e => {
      e.preventDefault();
      const form = e.currentTarget;
      const inp = el.querySelector('#kanbanQuickAddInp');
      const btn = form?.querySelector('button[type="submit"]');
      const title = (inp?.value || '').trim();
      if (!title || form?.dataset.inFlight === '1') return;
      const pid = activeProjectIdFallback();
      const areaId = resolveQuickAddAreaId(pid);
      const targetMsId = state.milestoneId ? String(state.milestoneId).trim() : null;
      const idemKey = (typeof makeIdempotencyKey === 'function') ? (form.dataset.idemKey || makeIdempotencyKey()) : `qa-${Date.now()}`;
      form.dataset.idemKey = idemKey;
      form.dataset.inFlight = '1';
      const doSubmit = async () => {
        try {
          const payload = {
            project_id: pid,
            milestone_id: targetMsId,
            title,
            priority: 'P1',
          };
          if (areaId) payload.area_id = areaId;
          const created = await api('/api/tasks', {
            method: 'POST',
            headers: (typeof idempotencyHeaders === 'function') ? idempotencyHeaders(idemKey) : { 'X-Idempotency-Key': idemKey },
            body: JSON.stringify(payload),
          });
          delete form.dataset.idemKey;
          inp.value = '';
          if (typeof wbsShowQuickAddToast === 'function') wbsShowQuickAddToast(created, title, targetMsId);
          else toast(`할일 "${title}" 추가됨`, 'ok');
          await refreshAll();
        } catch (err) { toast(err.message, 'err'); }
        finally { delete form.dataset.inFlight; }
      };
      if (typeof runWithSubmitGuard === 'function' && btn) await runWithSubmitGuard(btn, doSubmit, { busyLabel: '…' });
      else await doSubmit();
    });

    // 멀티 선택 체크박스 & 일괄 상태 전이
    el.querySelector('#chkAllTasksTbl')?.addEventListener('change', e => {
      if (e.target.checked) tasks.forEach(t => state.selectedTasks.add(t.task_id));
      else state.selectedTasks.clear();
      renderTasksView(el);
    });
    el.querySelectorAll('[data-tc-chk]').forEach(chk => chk.addEventListener('click', e => {
      e.stopPropagation();
      const id = chk.dataset.tcChk;
      if (chk.checked) state.selectedTasks.add(id); else state.selectedTasks.delete(id);
      renderTasksView(el);
    }));
    el.querySelector('#btnBulkClear')?.addEventListener('click', () => {
      state.selectedTasks.clear();
      renderTasksView(el);
    });
    el.querySelectorAll('[data-bulk-st]').forEach(b => b.addEventListener('click', async () => {
      const targetSt = b.dataset.bulkSt;
      const ids = Array.from(state.selectedTasks);
      if (targetSt === 'running' && ids.length === 1) {
        const one = (state.tasks || []).find(x => x.task_id === ids[0]);
        if (one && !hasTaskAssignee(one)) {
          openAssignBeforeRunModal(one, {
            onSuccess: async () => { state.selectedTasks.clear(); await refreshAll(); }
          });
          return;
        }
      }
      const batchItems = [];
      let ok = 0, fail = 0, skippedUnassigned = 0;
      for (const id of ids) {
        const tk = (state.tasks || []).find(x => x.task_id === id);
        if (targetSt === 'running' && tk && !hasTaskAssignee(tk)) { skippedUnassigned++; continue; }
        try {
          await api(`/api/tasks/${encodeURIComponent(id)}/transition`, {
            method: 'POST', body: JSON.stringify({ status: targetSt, actor: 'human' }), _undoCollector: batchItems
          });
          ok++;
        } catch { fail++; }
      }
      const batchUndoId = commitUndoBatch(`한꺼번에 상태 바꾸기(${tasksStatusLabel(targetSt)})`, batchItems);
      state.selectedTasks.clear();
      const skipTxt = skippedUnassigned ? ` · 맡은 쪽 없음 ${skippedUnassigned}건 제외` : '';
      toast(`상태 바꾸기(${tasksStatusLabel(targetSt)}): 성공 ${ok}건${fail ? ` · 불가 ${fail}건` : ''}${skipTxt}`, (fail || skippedUnassigned) ? 'info' : 'ok', undoToastAction(batchUndoId));
      await refreshAll();
    }));

    const runPlnBulkPatch = async (patchObj, label) => {
      const ids = Array.from(state.selectedTasks);
      if (!ids.length) return;
      const batchItems = [];
      let ok = 0, fail = 0;
      for (const id of ids) {
        try {
          await api(`/api/tasks/${encodeURIComponent(id)}`, { method: 'PATCH', body: JSON.stringify(patchObj), _undoCollector: batchItems });
          ok++;
        } catch { fail++; }
      }
      const batchUndoId = commitUndoBatch(`한꺼번에 ${label}`, batchItems);
      state.selectedTasks.clear();
      toast(`${label}: 성공 ${ok}건${fail ? ` · 불가 ${fail}건` : ''}`, fail ? 'info' : 'ok', undoToastAction(batchUndoId));
      await refreshAll();
    };
    el.querySelector('#selBulkPriority')?.addEventListener('change', async e => {
      if (!e.target.value) return;
      await runPlnBulkPatch({ priority: e.target.value }, `중요도(${e.target.value})`);
    });
    el.querySelector('#selBulkAssignee')?.addEventListener('change', async e => {
      if (e.target.value === '__none__') return;
      await runPlnBulkPatch(buildAssigneePatchPayload(e.target.value), '담당 바꾸기');
    });
    el.querySelector('#selBulkMilestone')?.addEventListener('change', async e => {
      if (e.target.value === '__none__') return;
      await runPlnBulkPatch({ milestone_id: e.target.value }, '목표 옮기기');
    });
    el.querySelector('#selBulkDue')?.addEventListener('change', async e => {
      const preset = String(e.target.value || '').trim();
      if (!preset) return;
      const dueMs = tasksQuickDueDateMs(preset);
      await runPlnBulkPatch({ due_at: dueMs }, `마감(${tasksDuePresetLabel(preset)})`);
    });
    el.querySelectorAll('[data-due-pop]').forEach(btn => btn.addEventListener('click', e => {
      e.preventDefault();
      e.stopPropagation();
      const tid = btn.dataset.duePop;
      const tk = (state.tasks || []).find(x => x && x.task_id === tid);
      if (tk) openTaskDuePopover(btn, tk);
    }));
    el.querySelector('#tblQuickAddInp')?.addEventListener('keydown', ev => {
      const ime = (typeof isImeComposing === "function") ? isImeComposing(ev) : Boolean(ev && (ev.isComposing || ev.keyCode === 229 || ev.which === 229));
      if (ime && ev.key === 'Enter') ev.preventDefault();
    });
    el.querySelector('#tblQuickAddForm')?.addEventListener('submit', async e => {
      e.preventDefault();
      const form = e.currentTarget;
      const inp = el.querySelector('#tblQuickAddInp');
      const btn = form?.querySelector('button[type="submit"]');
      const title = (inp?.value || '').trim();
      if (!title || form?.dataset.inFlight === '1') return;
      const pid = activeProjectIdFallback();
      const areaId = resolveQuickAddAreaId(pid);
      const targetMsId = state.milestoneId ? String(state.milestoneId).trim() : null;
      const idemKey = (typeof makeIdempotencyKey === 'function') ? (form.dataset.idemKey || makeIdempotencyKey()) : `tqa-${Date.now()}`;
      form.dataset.idemKey = idemKey;
      form.dataset.inFlight = '1';
      const doSubmit = async () => {
        try {
          const payload = {
            project_id: pid,
            milestone_id: targetMsId,
            title,
            priority: f.priority || 'P1',
          };
          if (areaId) payload.area_id = areaId;
          const created = await api('/api/tasks', {
            method: 'POST',
            headers: (typeof idempotencyHeaders === 'function') ? idempotencyHeaders(idemKey) : { 'X-Idempotency-Key': idemKey },
            body: JSON.stringify(payload),
          });
          delete form.dataset.idemKey;
          inp.value = '';
          if (typeof wbsShowQuickAddToast === 'function') wbsShowQuickAddToast(created, title, targetMsId);
          else toast(`할일 "${title}" 추가됨`, 'ok');
          await refreshAll();
        } catch (err) { toast(err.message || String(err), 'err'); }
        finally { delete form.dataset.inFlight; }
      };
      if (typeof runWithSubmitGuard === 'function' && btn) await runWithSubmitGuard(btn, doSubmit, { busyLabel: '저장하는 중…' });
      else await doSubmit();
    });
    el.querySelector('#btnTaskCols')?.addEventListener('click', e => {
      e.stopPropagation();
      const prev = document.getElementById('plnColPop');
      if (prev) { prev.remove(); return; }
      const rect = e.currentTarget.getBoundingClientRect();
      const labels = [['id','번호'],['assignee','담당'],['area','영역'],['priority','중요도'],['status','상태'],['pr','PR'],['due','마감']];
      const pop = document.createElement('div');
      pop.id = 'plnColPop';
      pop.className = 'pln-col-pop';
      pop.setAttribute('role', 'menu');
      pop.innerHTML = labels.map(([k, lbl]) => `<label class="pln-col-opt"><input type="checkbox" data-pln-col="${k}" ${plnCols[k] ? 'checked' : ''}><span>${lbl}</span></label>`).join('');
      pop.style.left = `${Math.min(window.innerWidth - 190, Math.max(12, rect.left))}px`;
      pop.style.top = `${Math.min(window.innerHeight - 240, rect.bottom + 6)}px`;
      document.body.appendChild(pop);
      const ac = new AbortController();
      const closePop = () => { ac.abort(); pop.remove(); };
      pop.querySelectorAll('[data-pln-col]').forEach(chk => chk.addEventListener('change', () => {
        plnCols[chk.dataset.plnCol] = chk.checked;
        try { localStorage.setItem('pt.tasks.cols', JSON.stringify(plnCols)); } catch {}
        renderTasksView(el);
      }));
      setTimeout(() => {
        document.addEventListener('click', ev => { if (!pop.contains(ev.target)) closePop(); }, { signal: ac.signal });
        window.addEventListener('keydown', ev => {
          const ime = (typeof isImeComposing === "function") ? isImeComposing(ev) : Boolean(ev && (ev.isComposing || ev.keyCode === 229 || ev.which === 229));
          if (ime) return;
          if (ev.key === 'Escape') closePop();
        }, { signal: ac.signal });
      }, 0);
    });

    // 카드 호버 퀵액션 (다음 단계 옮기기 · 막힘은 답하고 풀기 모달 경유)
    el.querySelectorAll('[data-tc-adv]').forEach(b => b.addEventListener('click', async e => {
      e.stopPropagation();
      const id = b.dataset.tcAdv, st = b.dataset.tcNext;
      const tk = (state.tasks || []).find(x => x.task_id === id) || { task_id: id };
      const curSt = String(tk.status || '').toLowerCase();
      if ((curSt === 'blocked' || curSt === 'failed') && typeof openUnblockModal === 'function') {
        openUnblockModal(tk, { targetStatus: st });
        return;
      }
      try {
        const r = await transitionTaskWithAssigneeGuard(tk, st, {
          onSuccess: async res => {
            if (st !== 'blocked' && st !== 'failed') {
              const localTask = (state.tasks || []).find(x => x.task_id === id);
              if (localTask) localTask.block_reason = null;
            }
            toast(`"${tk.title || '할일'}" → ${tasksStatusLabel(st)}`, 'ok', undoToastAction(res?._undoEntryId));
            await refreshAll();
          }
        });
        if (r && r.prompted) return;
      } catch (err) { toast(err.message, 'err'); }
    }));

    // 카드 빠른 취소 (안 하기로) & 대기열 순서 버튼 (↑/↓)
    const getQueuedOrderedList = () => tasks
      .filter(t => ['queued', 'requeued', 'assigned'].includes(String(t.status || '').toLowerCase()) && tasksResolveUnresolvedDeps(t).length === 0)
      .slice()
      .sort(tasksPickupCompare);
    el.querySelectorAll('[data-tc-cancel]').forEach(b => b.addEventListener('click', e => {
      e.stopPropagation();
      const id = b.dataset.tcCancel;
      const tk = (state.tasks || []).find(x => x.task_id === id);
      if (tk && typeof openCancelTaskModal === 'function') openCancelTaskModal(tk);
    }));
    el.querySelectorAll('[data-tc-qmove]').forEach(b => b.addEventListener('click', async e => {
      e.stopPropagation();
      const dir = b.dataset.tcQmove;
      const id = b.dataset.taskId;
      const qList = getQueuedOrderedList();
      const idx = qList.findIndex(x => x.task_id === id);
      if (idx < 0) return;
      const toIdx = dir === 'up' ? idx - 1 : idx + 1;
      await tasksReorderQueued(qList, id, toIdx);
    }));

    // 칸반 드래그앤드롭 상태 전이 & 대기열 순서 바꾸기
    let draggedTaskId = '';
    let draggedFromCol = '';
    el.querySelectorAll('.task-card[draggable="true"]').forEach(card => {
      card.addEventListener('dragstart', e => {
        draggedTaskId = card.dataset.taskId || '';
        draggedFromCol = card.closest('.kanban-col[data-drop-col]')?.dataset.dropCol || '';
        card.classList.add('dragging');
        e.dataTransfer.setData('text/plain', draggedTaskId);
      });
      card.addEventListener('dragend', () => {
        draggedTaskId = '';
        draggedFromCol = '';
        card.classList.remove('dragging');
        el.querySelectorAll('.kanban-col[data-drop-col="queued"] .task-card').forEach(c => {
          c.style.boxShadow = '';
        });
      });
    });
    const queuedCol = el.querySelector('.kanban-col[data-drop-col="queued"]');
    if (queuedCol) {
      queuedCol.querySelectorAll('.task-card[data-pickup-idx]').forEach(card => {
        card.addEventListener('dragover', e => {
          if (draggedFromCol !== 'queued' || !draggedTaskId || draggedTaskId === card.dataset.taskId) return;
          e.preventDefault();
          e.stopPropagation();
          const rect = card.getBoundingClientRect();
          const before = (e.clientY - rect.top) < rect.height / 2;
          card.style.boxShadow = before ? '0 -2px 0 0 var(--cyan, #06b6d4)' : '0 2px 0 0 var(--cyan, #06b6d4)';
        });
        card.addEventListener('dragleave', () => { card.style.boxShadow = ''; });
        card.addEventListener('drop', async e => {
          card.style.boxShadow = '';
          const tid = e.dataTransfer.getData('text/plain') || draggedTaskId;
          if (draggedFromCol !== 'queued' || !tid) return;
          e.preventDefault();
          e.stopPropagation();
          const targetId = card.dataset.taskId;
          if (!targetId || tid === targetId) return;
          const qList = getQueuedOrderedList();
          const fromIdx = qList.findIndex(x => x.task_id === tid);
          const rawToIdx = qList.findIndex(x => x.task_id === targetId);
          if (fromIdx < 0 || rawToIdx < 0) return;
          const rect = card.getBoundingClientRect();
          const before = (e.clientY - rect.top) < rect.height / 2;
          let toIdx = before ? rawToIdx : rawToIdx + 1;
          if (fromIdx < toIdx) toIdx--;
          await tasksReorderQueued(qList, tid, toIdx);
        });
      });
    }
    el.querySelectorAll('.kanban-col[data-drop-col]').forEach(col => {
      col.addEventListener('dragover', e => { e.preventDefault(); col.classList.add('drop-over'); });
      col.addEventListener('dragleave', () => col.classList.remove('drop-over'));
      col.addEventListener('drop', async e => {
        e.preventDefault();
        col.classList.remove('drop-over');
        const tid = e.dataTransfer.getData('text/plain');
        const targetSt = col.dataset.dropCol;
        if (!tid || !targetSt) return;
        if (draggedFromCol === 'queued' && targetSt === 'queued') return;
        const tk = (state.tasks || []).find(x => x.task_id === tid) || { task_id: tid };
        if (draggedFromCol === 'blocked' && targetSt !== 'blocked' && targetSt !== 'cancelled' && targetSt !== 'done' && typeof openUnblockModal === 'function') {
          openUnblockModal(tk, { targetStatus: targetSt });
          return;
        }
        try {
          const r = await transitionTaskWithAssigneeGuard(tk, targetSt, {
            onSuccess: async res => {
              toast(`"${tk.title || '할일'}" → ${tasksStatusLabel(targetSt)}`, 'ok', undoToastAction(res?._undoEntryId));
              await refreshAll();
            }
          });
          if (r && r.prompted) return;
        } catch (err) { toast(`옮길 수 없음: ${err.message}`, 'err'); }
      });
    });

    el.querySelectorAll('[data-task-id]').forEach(c => c.addEventListener('click', e => {
      if (e.target.closest('button, input')) return;
      const tid = c.dataset.taskId;
      if (tid) { e.preventDefault(); openRef({ kind: 'task', id: tid }); }
    }));
    }, { resetTop: changedMode });
  }
