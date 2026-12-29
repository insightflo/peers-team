
  // =========================================================
  // 뷰 ② 할일 보드 (LIVE 맥박바 + 5열 칸반 ↔ 영역×장치 스윔레인 ↔ 표)
  // =========================================================
  function areaColorBadge(areaName) {
    const colors = { docs: 'indigo', shared: 'cyan', api: 'violet', web: 'ok', infra: 'warn' };
    const cls = colors[String(areaName || '').toLowerCase()] || '';
    return `<span class="badge ${cls}">${esc(areaName || 'etc')}</span>`;
  }

  function leaseBarHtml(t) {
    if (!t.lease_until) return '';
    const remMs = Number(t.lease_until) - Date.now();
    const pct = Math.max(4, Math.min(100, Math.round((remMs / (30 * 60000)) * 100)));
    const cls = remMs < 5 * 60000 ? 'danger' : remMs < 12 * 60000 ? 'warn' : '';
    const lbl = remMs > 0 ? `리스 ${Math.ceil(remMs / 60000)}m` : '리스 만료';
    return `
      <div title="${lbl}">
        <div style="display:flex;justify-content:space-between;font:600 9.5px var(--mono);color:var(--muted)"><span>${lbl}</span><span>${pct}%</span></div>
        <div class="lease-bar"><div class="lease-fill ${cls}" style="width:${pct}%"></div></div>
      </div>
    `;
  }

  function loadTaskBoardPrefs() {
    let wip = { running: 4, verifying: 3, blocked: 2 };
    try {
      const saved = JSON.parse(localStorage.getItem('pt.kanban.wip') || 'null');
      if (saved && typeof saved === 'object') wip = { ...wip, ...saved };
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

  function taskCardHtml(t) {
    // WT-01: 인스펙터가 실제로 열려 있을 때만 선택 상태를 표시 (닫힌 뒤 잔여 선택 테두리 방지)
    const inspOpen = isMobileViewport()
      ? Boolean(document.getElementById('rightInspector')?.classList.contains('mob-open'))
      : Boolean(state.desktopInspOpen);
    const isSel = inspOpen && state.selected && state.selected.id === t.task_id;
    const isChecked = Boolean(state.selectedTasks && state.selectedTasks.has(t.task_id));
    const prefs = loadTaskBoardPrefs();
    const isOneWay = t.merge_danger_door === 'one-way' || t.priority === 'P0';
    const nextSt = nextQuickStatus(t.status);
    // ---- UXI-R04 (#56): 카드 맥락 칩 (설계·이슈·체크리스트·이력) ----
    const uxiCtx = [];
    if (t.spec_path || t.spec_url) uxiCtx.push({ icon: 'file', text: '설계' });
    if (t.issue_number) uxiCtx.push({ icon: '', text: `#${t.issue_number}` });
    if (Number(t.checklist_total || 0) > 0) uxiCtx.push({ icon: '', text: `✓ ${t.checklist_done || 0}/${t.checklist_total}` });
    if (Number(t.comment_count || 0) > 0) uxiCtx.push({ icon: 'chat', text: `${t.comment_count}` });
    const uxiAssigneeHtml = formatTaskAssigneeHtml(t);
    const isBlockedCard = t.status === 'blocked' || t.status === 'failed';
    return `
      <div class="task-card ${isSel ? 'selected' : ''} ${isChecked ? 'is-checked' : ''} ${prefs.compact ? 'compact-card' : ''}" data-task-id="${esc(t.task_id)}" draggable="true">
        <div class="tc-hover-bar">
          ${nextSt ? `<button type="button" class="tc-qbtn" data-tc-adv="${esc(t.task_id)}" data-tc-next="${esc(nextSt)}" title="다음 단계(${esc(nextSt)})로 전이" aria-label="다음 단계로 전이">→</button>` : ''}
          <button type="button" class="tc-qbtn" data-tc-copy="${esc(t.task_id)}" title="과제 ID 복사" aria-label="과제 ID 복사">⧉</button>
        </div>
        <div class="tc-top">
          <div style="display:flex;align-items:center;gap:4px;min-width:0;flex-wrap:wrap;overflow:visible">
            <label class="tc-chk-wrap" onclick="event.stopPropagation()">
              <input type="checkbox" class="tc-chk" data-tc-chk="${esc(t.task_id)}" ${isChecked ? 'checked' : ''} aria-label="${esc(t.title)} 선택">
            </label>
            ${areaColorBadge(t.area_name || t.area_id)}
            ${isOneWay ? `<span class="badge danger" title="사람 승인 필수 / P0 주의">승인필수</span>` : `<span class="badge">${esc(t.priority || 'P1')}</span>`}
            ${isTaskQuietOrStuck(t) ? `<span class="badge warn" title="${esc(taskStuckReasonKo(t))}">멈춘 것 같음</span>` : ''}
            ${t.status === 'human_closed' ? statusBadge('human_closed') : ''}
          </div>
          ${t.pr_number ? `<span class="badge cyan tc-id">PR #${t.pr_number}</span>` : `<span class="mono muted tc-id" title="${esc(t.task_id)}">${esc(fmtHumanId(t.task_id, 'task'))}</span>`}
        </div>
        <div class="tc-title task-title">${esc(t.title)}</div>
        ${isBlockedCard ? `<div class="tc-block-reason muted" style="font-size:11px;margin-top:3px">차단 이유: ${esc(resolveBlockReasonLabel(t))}</div>` : ''}
        ${uxiCtx.length ? `<div class="uxi-card-ctx">${uxiCtx.map(c => `<span class="uxi-ctx-chip">${c.icon ? `${icoSvg(c.icon, 11)} ` : ''}${esc(c.text)}</span>`).join('')}</div>` : ''}
        <div class="tc-lease-wrap">${leaseBarHtml(t)}</div>
        <div class="tc-foot">
          <span class="mono soft tc-assignee">${uxiAssigneeHtml}</span>
          <span class="tc-actions ${isBlockedCard ? 'w2-blocked-acts' : ''}">
            ${isBlockedCard ? `<button type="button" class="tc-blockreason-btn" data-tc-blockreason="${esc(t.task_id)}" title="이력·타임라인에서 차단 사유 확인" aria-label="${esc(t.title)} 차단 사유 보기">사유 보기</button>` : ''}
            ${(t.status === 'blocked' || t.status === 'failed') && nextSt ? `<button type="button" class="tc-unblock-btn" data-tc-adv="${esc(t.task_id)}" data-tc-next="${esc(nextSt)}" title="차단 해제 후 ${esc(nextSt)} 단계로 전이" aria-label="${esc(t.title)} 차단 해제">해제 →</button>` : ''}
            <button type="button" class="tc-move-btn" data-tc-move="${esc(t.task_id)}" aria-label="${esc(t.title)} 상태 변경">상태 변경</button>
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
    state.taskFacets = state.taskFacets || { status: '', priority: '', area: '', host: '', blockedOnly: false, withPrOnly: false, mineOnly: false };
    const prefs = loadTaskBoardPrefs();

    const baseTasks = state.tasks.filter(t => matchSearch(t.task_id, t.title, t.assignee_id, t.assignee_person_id, t.assignee_person, t.assignee_name, t.area_name, t.branch || t.branch_name));
    const mineCount = baseTasks.filter(t => isTaskAssignedToMe(t)).length;
    const f = state.taskFacets;
    let tasks = baseTasks.filter(t => {
      if (f.mineOnly && !isTaskAssignedToMe(t)) return false;
      if (f.status && (f.status === 'done' ? !isTaskProgressDoneStatus(t.status) : t.status !== f.status)) return false;
      if (f.priority && String(t.priority || 'P1').toUpperCase() !== f.priority) return false;
      if (f.area && (t.area_id || t.area_name || '') !== f.area) return false;
      if (f.host && (t.assignee_host || '__unassigned__') !== f.host) return false;
      if (f.blockedOnly && t.status !== 'blocked' && t.status !== 'failed') return false;
      if (f.withPrOnly && !t.pr_number && !(t.evidence_count > 0)) return false;
      return true;
    });

    const prioRank = p => ({ P0: 0, P1: 1, P2: 2, P3: 3 }[String(p || 'P1').toUpperCase()] ?? 4);
    tasks.sort((a, b) => {
      if (prefs.sort === 'updated') return Number(b.updated_at || 0) - Number(a.updated_at || 0);
      if (prefs.sort === 'due') return Number(a.due_at || 9e15) - Number(b.due_at || 9e15);
      if (prefs.sort === 'attempts') return Number(b.attempt || 0) - Number(a.attempt || 0);
      const blkDiff = Number(b.status === 'blocked' || b.status === 'failed') - Number(a.status === 'blocked' || a.status === 'failed');
      return blkDiff || (prioRank(a.priority) - prioRank(b.priority)) || Number(b.updated_at || 0) - Number(a.updated_at || 0);
    });

    const liveTasks = tasks.filter(t => !isHumanAssignedTask(t) && (t.status === 'running' || t.status === 'verifying' || t.status === 'accepted' || t.status === 'dispatched') && !isTaskQuietOrStuck(t));
    const activeFacetCount = [f.status, f.priority, f.area, f.host, f.blockedOnly ? '1' : '', f.withPrOnly ? '1' : '', f.mineOnly ? '1' : ''].filter(Boolean).length;
    const areaOpts = Array.from(new Map(state.areas.map(a => [a.area_id, a.name || a.area_id])).entries());
    const hostOpts = Array.from(new Set(state.devices.map(d => d.host_id).concat(baseTasks.map(t => t.assignee_host).filter(Boolean))));

    const plnColDefaults = { id: true, assignee: true, area: true, priority: true, status: true, pr: true, due: true };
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
            <thead><tr><th style="width:28px"><input type="checkbox" class="tc-chk" id="chkAllTasksTbl" ${tasks.length > 0 && tasks.every(t => state.selectedTasks.has(t.task_id)) ? 'checked' : ''} aria-label="표 전체 선택"></th>${plnCols.id ? '<th>ID</th>' : ''}${plnCols.assignee ? '<th>장치·담당</th>' : ''}${plnCols.area ? '<th>영역/브랜치</th>' : ''}<th>과제 제목</th>${plnCols.priority ? '<th>우선순위</th>' : ''}${plnCols.status ? '<th>상태</th>' : ''}${plnCols.pr ? '<th>PR</th>' : ''}${plnCols.due ? '<th>기한</th>' : ''}</tr></thead>
            <tbody>
              ${tasks.length ? tasks.map(t => `
                <tr data-task-id="${esc(t.task_id)}" style="cursor:pointer" class="${state.selectedTasks.has(t.task_id) ? 'active-row' : ''}">
                  <td><input type="checkbox" class="tc-chk" data-tc-chk="${esc(t.task_id)}" ${state.selectedTasks.has(t.task_id) ? 'checked' : ''} aria-label="${esc(t.title)} 선택"></td>
                  ${plnCols.id ? `<td class="mono" title="${esc(t.task_id)}">${esc(fmtHumanId(t.task_id, 'task'))}</td>` : ''}
                  ${plnCols.assignee ? `<td><button type="button" class="cir-inline-pick" data-cir-pick="assignee" data-task-id="${esc(t.task_id)}" title="클릭하여 담당자 바로 변경" aria-haspopup="menu">${formatTaskAssigneeHtml(t, { dashForMissingHost: true })}</button></td>` : ''}
                  ${plnCols.area ? `<td class="mono">${esc(t.area_name || t.area_id)}</td>` : ''}
                  <td><b>${esc(t.title)}</b></td>
                  ${plnCols.priority ? `<td><button type="button" class="cir-inline-pick" data-cir-pick="priority" data-task-id="${esc(t.task_id)}" title="클릭하여 우선순위 바로 변경" aria-haspopup="menu"><span class="badge">${esc(t.priority)}</span></button></td>` : ''}
                  ${plnCols.status ? `<td><button type="button" class="cir-inline-pick" data-cir-pick="status" data-task-id="${esc(t.task_id)}" title="클릭하여 상태 바로 변경" aria-haspopup="menu">${statusBadge(t.status)}</button></td>` : ''}
                  ${plnCols.pr ? `<td class="mono">${t.pr_number ? `#${t.pr_number}` : '-'}</td>` : ''}
                  ${plnCols.due ? `<td class="mono">${fmtDate(t.due_at)}</td>` : ''}
                </tr>
              `).join('') : `<tr><td colspan="${plnVisibleCols}" class="muted" style="text-align:center;padding:24px">일치하는 과제가 없습니다.</td></tr>`}
            </tbody>
          </table>
          <form id="tblQuickAddForm" class="pln-quick-add" aria-label="표 하단 빠른 과제 추가">
            <input id="tblQuickAddInp" type="text" placeholder="+ 이 조건으로 새 할일 추가 후 Enter..." autocomplete="off" aria-label="빠른 할일 제목">
            <button type="submit" class="btn xs primary">추가</button>
          </form>
        </div>
        <div class="mob-task-cards">
          ${tasks.length ? tasks.map(t => taskCardHtml(t)).join('') : '<div class="muted" style="text-align:center;padding:20px">일치하는 과제가 없습니다.</div>'}
        </div>
      `;
    } else if (state.taskViewMode === 'matrix') {
      // 스윔레인 매트릭스 (영역×장치 | 마일스톤×상태 | 장치×상태) + 모바일 접기 아코디언
      if (prefs.groupBy === 'milestone' || prefs.groupBy === 'host') {
        const stCols = [
          { key: 'queued', label: '대기', match: s => s === 'queued' || s === 'requeued' || s === 'assigned' },
          { key: 'running', label: '실행', match: s => s === 'dispatched' || s === 'accepted' || s === 'running' },
          { key: 'verifying', label: '검증', match: s => s === 'verifying' || s === 'verified' },
          { key: 'blocked', label: '차단', match: s => s === 'blocked' || s === 'failed' },
          { key: 'done', label: '완료', match: s => isTaskProgressDoneStatus(s) },
        ];
        const rowDefs = prefs.groupBy === 'milestone'
          ? [...(state.overview?.milestones || []).map(m => ({ id: m.milestone_id, name: m.title || m.milestone_id })), { id: '__none__', name: '미지정 마일스톤' }]
          : [...state.devices.map(d => ({ id: d.host_id, name: d.display_name || d.host_id })), { id: '__unassigned__', name: '미배정' }];
        bodyHtml = `
          <div class="swim-wrap">
            <table class="swim-table">
              <thead><tr><th>${prefs.groupBy === 'milestone' ? '마일스톤 \\ 상태' : '장치 \\ 상태'}</th>${stCols.map(c => `<th>${c.label}</th>`).join('')}</tr></thead>
              <tbody>
                ${rowDefs.map(rd => {
                  const rowItems = tasks.filter(t => prefs.groupBy === 'milestone' ? (t.milestone_id || '__none__') === rd.id : (t.assignee_host || '__unassigned__') === rd.id);
                  const rowCancelled = rowItems.filter(t => t.status === 'cancelled');
                  return `<tr><td class="swim-area-col"><b>${esc(truncText(rd.name, 20))}</b><div class="mono muted tabular-nums" style="font-size:10px">${rowItems.length - rowCancelled.length}건${rowCancelled.length > 0 ? ` · 취소 ${rowCancelled.length}` : ''}</div></td>${stCols.map(c => {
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
              const cancelCnt = rowItems.filter(t => t.status === 'cancelled').length;
              return `<details class="mob-swim-acc" ${rowItems.length > 0 ? 'open' : ''}>
                <summary>
                  <span style="min-width:0;overflow:hidden;text-overflow:ellipsis;white-space:nowrap">${esc(rd.name)}</span>
                  <span style="display:inline-flex;gap:5px;flex-shrink:0">
                    ${blkCnt ? `<span class="badge danger">차단 ${blkCnt}</span>` : ''}
                    ${cancelCnt > 0 ? `<span class="badge tabular-nums">취소 ${cancelCnt}</span>` : ''}
                    <span class="badge tabular-nums">${rowItems.length - cancelCnt}건</span>
                  </span>
                </summary>
                <div class="mob-swim-acc-body">${rowItems.length ? rowItems.map(taskCardHtml).join('') : '<div class="muted" style="font-size:12px">할당된 과제가 없습니다.</div>'}</div>
              </details>`;
            }).join('')}
          </div>`;
      } else {
        const areaRows = state.areas.length
          ? state.areas.map(a => ({ id: a.area_id, name: a.name || a.area_id }))
          : Array.from(new Set(tasks.map(t => t.area_id || 'etc'))).map(id => ({ id, name: id }));
        const devCols = [
          ...state.devices.map(d => ({ id: d.host_id, label: `${d.host_id} (${d.display_name})` })),
          { id: '__unassigned__', label: '미배정' }
        ];
        bodyHtml = `
          <div class="swim-wrap">
            <table class="swim-table">
              <thead>
                <tr>
                  <th>영역 \\ 장치</th>
                  ${devCols.map(c => `<th>${esc(c.label)}</th>`).join('')}
                </tr>
              </thead>
              <tbody>
                ${areaRows.map(ar => `
                  <tr>
                    <td class="swim-area-col">${areaColorBadge(ar.name)}<div class="muted" style="font:500 10px var(--mono);margin-top:3px">${tasks.filter(t => (t.area_id || 'etc') === ar.id).length}건</div></td>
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
                    ${blkCnt ? `<span class="badge danger">차단 ${blkCnt}</span>` : ''}
                    <span class="badge tabular-nums">${areaItems.length}건</span>
                  </span>
                </summary>
                <div class="mob-swim-acc-body">${areaItems.length ? areaItems.map(taskCardHtml).join('') : '<div class="muted" style="font-size:12px">할당된 과제가 없습니다.</div>'}</div>
              </details>`;
            }).join('')}
          </div>
        `;
      }
    } else {
      // 기본: 5-열 상태 흐름 칸반 (WIP 한도 · 드래그앤드롭 · 열 접기 · 빠른 추가 · 모바일 스냅 피크 & 상태 점프 필)
      const cols = [
        { key: 'queued', short: '대기', label: '대기', match: s => s === 'queued' || s === 'requeued' || s === 'assigned' },
        { key: 'running', short: '진행', label: '실행 중', match: s => s === 'dispatched' || s === 'accepted' || s === 'running' },
        { key: 'verifying', short: '검증', label: '검증 중', match: s => s === 'verifying' || s === 'verified' },
        { key: 'blocked', short: '차단', label: '차단', match: s => s === 'blocked' || s === 'failed' },
        { key: 'done', short: '완료', label: '완료', match: s => isTaskProgressDoneStatus(s) }
      ];
      const cancelledItems = tasks.filter(t => t.status === 'cancelled');
      state.kanbanExpandedCols = state.kanbanExpandedCols || new Set();
      const mobPillsHtml = `<div class="mob-kanban-pills" id="mobKanbanPills" role="tablist" aria-label="칸반 상태 열 이동">
        ${cols.map((c, idx) => {
          const cnt = tasks.filter(t => c.match(t.status)).length;
          return `<button type="button" class="mob-kanban-pill ${idx === 0 ? 'active' : ''}" data-mob-kcol="${c.key}" role="tab" aria-selected="${idx === 0 ? 'true' : 'false'}">${c.short} <span class="mono tabular-nums">${cnt}</span>${c.key === 'done' && cancelledItems.length > 0 ? ` <span class="muted tabular-nums">· 취소 ${cancelledItems.length}</span>` : ''}</button>`;
        }).join('')}
      </div>`;
      const colDot = { queued: '', running: 'ok pulse', verifying: 'cyan', blocked: 'danger', done: 'ok' };
      bodyHtml = `${mobPillsHtml}<div class="kanban-cols-5" id="kanbanColsWrap" style="${prefs.hideEmpty ? 'display:flex;gap:10px;align-items:stretch' : ''}">${cols.map(c => {
        const items = tasks.filter(t => c.match(t.status));
        const hasVisibleCancelled = c.key === 'done' && cancelledItems.length > 0;
        const limit = Number(prefs.wip[c.key] || 0);
        const overWip = limit > 0 && items.length > limit;
        const autoCollapsed = prefs.hideEmpty && items.length === 0 && !hasVisibleCancelled && !state.kanbanExpandedCols.has(c.key);
        const isCollapsed = state.kanbanCollapsedCols.has(c.key) || autoCollapsed;
        return `
          <div class="kanban-col ${overWip ? 'wip-exceeded' : ''} ${isCollapsed ? 'collapsed-col' : ''}" data-drop-col="${c.key}" style="${prefs.hideEmpty && !isCollapsed ? 'flex:1;min-width:190px' : ''}">
            <div class="kanban-col-head">
              <span style="display:inline-flex;align-items:center;gap:6px;min-width:0">
                <button type="button" class="btn xs ghost" data-col-collapse="${c.key}" title="열 접기/펼치기" aria-label="${c.label} 열 접기" style="width:18px;padding:0">${isCollapsed ? '▸' : '▾'}</button>
                <span class="dot ${colDot[c.key] || ''}" aria-hidden="true"></span>
                <span>${c.label}</span>
              </span>
              <span style="display:inline-flex;align-items:center;gap:4px">
                <button type="button" class="kanban-wip-pill tabular-nums ${overWip ? 'over' : ''}" data-edit-wip="${c.key}" title="클릭하여 WIP 한도 변경 (현재 ${items.length}${limit ? '/' + limit : ''})">${items.length}${limit ? `/${limit}` : ''}${overWip ? ' ⚠' : ''}</button>
                ${hasVisibleCancelled ? `<span class="badge tabular-nums" title="취소된 과제는 완료 집계에서 제외됩니다">취소 ${cancelledItems.length}</span>` : ''}
                ${c.key === 'queued'
                  ? `<button type="button" class="mob-col-qadd-btn" id="btnMobQuickAddToggle" aria-expanded="${state.mobQuickAddOpen ? 'true' : 'false'}" aria-label="빠른 과제 추가 토글">+</button>`
                  : `<button type="button" class="mob-col-qadd-btn" data-col-add-task="${c.key}" aria-label="${c.short} 과제 추가">+</button>`}
              </span>
            </div>
            <div class="kanban-col-body">
              ${items.length ? items.map(taskCardHtml).join('') : (hasVisibleCancelled ? '' : `
                <div class="kanban-empty-col">
                  <span>항목 없음</span>
                  <button type="button" class="btn sm" data-col-add-task="${c.key}" style="width:100%">+ 이 상태에 할일 추가</button>
                </div>`)}
              ${hasVisibleCancelled ? `<div class="muted tabular-nums" style="font-size:11px;margin-top:6px;padding-top:6px;border-top:1px dashed var(--line)">취소 ${cancelledItems.length}</div>${cancelledItems.map(taskCardHtml).join('')}` : ''}
              ${c.key === 'queued' ? `
                <form class="kanban-quick-add ${state.mobQuickAddOpen ? '' : 'mob-qadd-hidden'}" id="kanbanQuickAddForm">
                  <input id="kanbanQuickAddInp" type="text" placeholder="+ 새 할일 추가..." autocomplete="off">
                  <button type="submit" class="btn xs primary" aria-label="빠른 과제 추가">+</button>
                </form>
              ` : ''}
            </div>
          </div>`;
      }).join('')}</div>`;
    }

    const selCount = state.selectedTasks.size;
    const bulkMsList = (state.overview && Array.isArray(state.overview.milestones)) ? state.overview.milestones : [];
    const bulkBarHtml = selCount > 0 ? `
      <div style="display:flex;justify-content:center">
        <div class="bulk-float-bar pln-bulk-bar" role="region" aria-label="선택 과제 일괄 작업">
          <span class="mono tabular-nums">${selCount}건 선택됨</span>
          <button type="button" class="btn xs" data-bulk-st="queued">→ 대기</button>
          <button type="button" class="btn xs cyan" data-bulk-st="running">→ 실행</button>
          <button type="button" class="btn xs emerald" data-bulk-st="done">→ 완료</button>
          <button type="button" class="btn xs danger" data-bulk-st="blocked">→ 차단</button>
          <span class="pln-bulk-sep" aria-hidden="true"></span>
          <select id="selBulkPriority" class="pln-bulk-sel" aria-label="일괄 우선순위 변경"><option value="">우선순위…</option><option value="P0">P0 긴급</option><option value="P1">P1 높음</option><option value="P2">P2 보통</option></select>
          <select id="selBulkAssignee" class="pln-bulk-sel" aria-label="일괄 담당자 배정"><option value="__none__">담당자…</option>${buildAssigneeSelectOptionsHtml(activeProjectIdFallback(), '', { unassignedLabel: '담당 없음' })}</select>
          <select id="selBulkMilestone" class="pln-bulk-sel" aria-label="일괄 마일스톤 이동"><option value="__none__">마일스톤…</option><option value="">마일스톤 해제</option>${bulkMsList.map(m => `<option value="${esc(m.milestone_id)}">${esc(fmtHumanId(m.milestone_id, 'milestone'))} · ${esc(truncText(m.title, 18))}</option>`).join('')}</select>
          <button type="button" class="btn xs ghost" id="btnBulkClear" style="color:inherit">선택 해제 (Esc)</button>
        </div>
      </div>` : '';
    const lcStages = [
      { key: 'queued', label: '대기', color: 'var(--muted)' },
      { key: 'running', label: '실행', color: 'var(--klic-accent)' },
      { key: 'verifying', label: '검증', color: 'var(--cyan)' },
      { key: 'verified', label: '승인대기', color: 'var(--indigo)' },
      { key: 'blocked', label: '차단', color: 'var(--red)' },
      { key: 'done', label: '완료', color: 'var(--emerald)' }
    ].map(st => ({
      ...st,
      cnt: baseTasks.filter(t => st.key === 'done' ? isTaskProgressDoneStatus(t.status) : t.status === st.key).length
    }));
    const lcTot = Math.max(1, baseTasks.filter(t => t.status !== 'cancelled').length);
    const kdxLifecycleHtml = baseTasks.length ? `
      <div class="kdx-lifecycle-bar" role="region" aria-label="에이전트 6단계 업무 분포">
        <div class="kdx-lc-track">${lcStages.filter(s => s.cnt > 0).map(s => `<button type="button" class="kdx-lc-seg" data-kdx-lc-st="${s.key}" style="flex:${s.cnt};background:${s.color}" title="${s.label} ${s.cnt}건 (${Math.round((s.cnt / lcTot) * 100)}%)" aria-label="${s.label} ${s.cnt}건 필터"></button>`).join('')}</div>
        <div class="kdx-lc-chips">
          ${lcStages.map(s => `<button type="button" class="kdx-lc-chip ${f.status === s.key ? 'active' : ''}" data-kdx-lc-st="${s.key}"><span class="dot" style="background:${s.color}"></span>${s.label} <span class="mono tabular-nums">${s.cnt}</span></button>`).join('')}
          ${hostOpts.slice(0, 4).map(h => `<button type="button" class="kdx-lc-chip ${f.host === h ? 'active' : ''}" data-kdx-lc-host="${esc(h)}">@${esc(h)}</button>`).join('')}
        </div>
      </div>` : '';
    const plnSavedList = typeof loadSavedViews === 'function' ? loadSavedViews().slice(0, 4) : [];

    const firstLive = liveTasks[0];
    const liveTickerText = liveTasks.length
      ? `LIVE ${liveTasks.length}명 가동 · ${firstLive.assignee_id || firstLive.assignee_host || '에이전트'} ${fmtHumanId(firstLive.task_id, 'task')}${liveTasks.length > 1 ? ` 외 ${liveTasks.length - 1}` : ''}`
      : 'LIVE 0명 가동 · 실행 중인 에이전트 없음';

    el.innerHTML = `
      <div class="tasks-view-root ${state.mobTaskSelectMode ? 'mob-select-mode' : ''}" style="display:flex;flex-direction:column;gap:6px;min-width:0">
      <div class="live-strip tasks-live-strip" id="tasksLiveStrip" role="button" tabindex="0" aria-label="실시간 가동 에이전트 보기">
        <span class="dot ok pulse" aria-hidden="true"></span>
        <span class="live-mob-ticker">${esc(liveTickerText)}</span>
        <span class="live-mob-chev" aria-hidden="true">›</span>
        <span class="live-desk-badges" style="display:inline-flex;align-items:center;gap:8px;flex-wrap:wrap">
          <b>가동 중 (${liveTasks.length})</b>
          ${liveTasks.length ? liveTasks.map(t => {
            const age = t.last_heartbeat ? fmtTimeAgo(t.last_heartbeat) : '진행중';
            return `<span class="badge" style="cursor:pointer" data-task-id="${esc(t.task_id)}" title="${esc(t.task_id)}"><span class="dot ok pulse" style="width:6px;height:6px"></span> ${esc(resolvePeerDisplayName(t.assignee_id || '', t))} · ${esc(fmtHumanId(t.task_id, 'task'))} · ${esc(taskStatusKo(t.status))} (${esc(age)})</span>`;
          }).join('') : '<span class="muted">현재 실행·검증 중인 에이전트가 없습니다.</span>'}
        </span>
      </div>

      <div class="toolbar tasks-toolbar">
        <div class="toolbar-left mob-scroll-strip">
          <div class="seg-pill work-view-seg" role="group" aria-label="할일 하위 보기 전환">
            <button type="button" data-work-subtab="tasks" class="active" aria-pressed="true">할일</button>
            <button type="button" data-work-subtab="areas" aria-pressed="false">영역·브랜치</button>
            <button type="button" data-work-subtab="inflight" aria-pressed="false">PR·배포</button>
          </div>
          <div class="seg-pill" id="taskModeSwitch">
            <button type="button" data-tmode="kanban" class="${state.taskViewMode === 'kanban' ? 'active' : ''}">칸반</button>
            <button type="button" data-tmode="matrix" class="${state.taskViewMode === 'matrix' ? 'active' : ''}">스윔레인</button>
            <button type="button" data-tmode="table" class="${state.taskViewMode === 'table' ? 'active' : ''}">표</button>
          </div>
          <button type="button" class="pf-pill pt-mine-chip ${f.mineOnly ? 'active' : ''}" id="btnFacetMine" aria-pressed="${f.mineOnly ? 'true' : 'false'}">내 할일 <span class="mono tabular-nums pt-mine-cnt">${mineCount}</span></button>
          <button type="button" class="btn xs desk-task-filter-btn ${state.deskTaskFiltersOpen || activeFacetCount > 0 ? 'primary' : ''}" id="btnDeskTaskFilters" aria-expanded="${state.deskTaskFiltersOpen || activeFacetCount > 0 ? 'true' : 'false'}">필터${activeFacetCount > 0 ? ` (${activeFacetCount})` : ''} ▾</button>
          <button type="button" class="btn sm mob-task-filter-btn ${activeFacetCount > 0 ? 'primary' : ''}" id="btnMobTaskFilter">필터${activeFacetCount > 0 ? ` (${activeFacetCount})` : ''}</button>
          <button type="button" class="btn sm mob-only ${state.mobTaskSelectMode ? 'primary' : ''}" id="btnMobTaskSelect" aria-pressed="${state.mobTaskSelectMode ? 'true' : 'false'}">선택</button>
          ${state.taskViewMode === 'matrix' ? `
            <select id="selMatrixGroup" class="btn sm" aria-label="스윔레인 그룹 기준">
              <option value="area" ${prefs.groupBy === 'area' ? 'selected' : ''}>그룹: 영역 × 장치</option>
              <option value="milestone" ${prefs.groupBy === 'milestone' ? 'selected' : ''}>그룹: 마일스톤 × 상태</option>
              <option value="host" ${prefs.groupBy === 'host' ? 'selected' : ''}>그룹: 장치 × 상태</option>
            </select>
          ` : ''}
          ${state.taskViewMode === 'table' ? `<button type="button" class="btn xs" id="btnTaskCols" aria-haspopup="menu" title="표시할 테이블 컬럼 선택">컬럼 표시 ▾</button>` : ''}
        </div>
        <div class="toolbar-right mob-scroll-strip">
          <select id="selTaskSort" class="btn sm" aria-label="과제 정렬">
            <option value="priority" ${prefs.sort === 'priority' ? 'selected' : ''}>정렬: 차단·우선순위</option>
            <option value="updated" ${prefs.sort === 'updated' ? 'selected' : ''}>정렬: 최근 수정</option>
            <option value="due" ${prefs.sort === 'due' ? 'selected' : ''}>정렬: 마감 임박</option>
            <option value="attempts" ${prefs.sort === 'attempts' ? 'selected' : ''}>정렬: 시도 횟수</option>
          </select>
          <button class="btn sm primary" id="btnAddTaskBoard">+ 과제 추가</button>
        </div>
      </div>

      <div class="task-filters-drawer ${(state.deskTaskFiltersOpen || activeFacetCount > 0) ? 'is-open' : ''}">
        ${kdxLifecycleHtml}
        <div class="task-facet-bar" role="region" aria-label="과제 패싯 필터">
        <div class="task-facet-group">
          <select id="facetStatus" class="btn xs" aria-label="상태 필터">
            <option value="">상태: 전체</option>
            ${['queued', 'running', 'verifying', 'verified', 'blocked', 'done', 'human_closed'].map(st => `<option value="${st}" ${f.status === st ? 'selected' : ''}>${esc(taskStatusKo(st))}</option>`).join('')}
          </select>
          <select id="facetArea" class="btn xs" aria-label="영역 필터">
            <option value="">영역: 전체</option>
            ${areaOpts.map(([id, nm]) => `<option value="${esc(id)}" ${f.area === id ? 'selected' : ''}>${esc(nm)}</option>`).join('')}
          </select>
          <select id="facetHost" class="btn xs" aria-label="장치 필터">
            <option value="">장치: 전체</option>
            ${hostOpts.map(h => `<option value="${esc(h)}" ${f.host === h ? 'selected' : ''}>${esc(h)}</option>`).join('')}
            <option value="__unassigned__" ${f.host === '__unassigned__' ? 'selected' : ''}>미배정</option>
          </select>
          <button type="button" class="pf-pill ${f.blockedOnly ? 'active' : ''}" id="btnFacetBlocked">차단만</button>
          <button type="button" class="pf-pill ${f.withPrOnly ? 'active' : ''}" id="btnFacetPr">PR·증거 있음</button>
        </div>
        <div class="task-facet-group">
          <span class="mono muted" style="font-size:10.5px">${tasks.length}/${baseTasks.length}건</span>
          ${activeFacetCount > 0 ? `<button type="button" class="btn xs danger-outline" id="btnClearTaskFacets">필터 초기화 (${activeFacetCount})</button>` : ''}
        </div>
      </div>
      <div class="pln-saved-views" role="group" aria-label="빠른 저장 필터 뷰">
        <button type="button" class="pln-sv-pill ${f.blockedOnly ? 'active' : ''}" data-pln-preset="blocked">차단·위험</button>
        <button type="button" class="pln-sv-pill ${f.withPrOnly ? 'active' : ''}" data-pln-preset="with_pr">PR·증거 검토</button>
        <button type="button" class="pln-sv-pill ${f.status === 'running' ? 'active' : ''}" data-pln-preset="running">진행 중</button>
        ${plnSavedList.map((sv, idx) => `<button type="button" class="pln-sv-pill" data-pln-sv-idx="${idx}">${esc(sv.name || `뷰 ${idx + 1}`)}</button>`).join('')}
        <button type="button" class="pln-sv-pill" id="btnPlnSaveView">+ 현재 뷰 저장</button>
      </div>
        <div class="task-filters-extra">
          <button type="button" class="btn xs ${prefs.compact ? 'primary' : ''}" id="btnTaskCompact" aria-pressed="${prefs.compact ? 'true' : 'false'}">컴팩트 카드</button>
          ${state.taskViewMode === 'kanban' ? `<button type="button" class="btn xs ${prefs.hideEmpty ? 'primary' : ''}" id="btnHideEmptyCols" aria-pressed="${prefs.hideEmpty ? 'true' : 'false'}">빈 열 접기</button>` : ''}
        </div>
      </div>

      ${tasks.length === 0 ? renderEmptyCoachingBox({
        title: baseTasks.length === 0 ? '등록된 과제가 아직 없습니다' : '조건에 맞는 과제가 없습니다',
        hint: baseTasks.length === 0
          ? '첫 과제를 만들면 연결된 MCP 에이전트가 next_task로 즉시 수임해 작업을 시작합니다.'
          : '적용 중인 패싯 필터나 검색어를 초기화하면 전체 과제를 다시 볼 수 있습니다.',
        ctaAttr: baseTasks.length === 0 ? 'data-empty-act="new-task"' : 'data-empty-act="clear-task-facets"',
        ctaLabel: baseTasks.length === 0 ? '+ 새 과제 만들기' : '필터 초기화',
        guideTab: 'quickstart'
      }) : ''}

      ${bodyHtml}
      ${bulkBarHtml}
      </div>
    `;

    // R04-01: 모바일 LIVE 티커 탭 -> 활성 에이전트 미니 시트
    el.querySelector('#tasksLiveStrip')?.addEventListener('click', e => {
      if (!isMobileViewport()) return;
      if (e.target.closest('[data-task-id]')) return;
      const body = liveTasks.length
        ? liveTasks.map(t => {
            const age = t.last_heartbeat ? fmtTimeAgo(t.last_heartbeat) : '진행중';
            return `<button type="button" class="mob-sheet-row" data-mob-live-tid="${esc(t.task_id)}">
              <span style="min-width:0;flex:1">
                <b>${esc(t.assignee_id || t.assignee_host || '에이전트')} · ${esc(fmtHumanId(t.task_id, 'task'))}</b><br>
                <small style="display:block;overflow:hidden;text-overflow:ellipsis;white-space:nowrap">${esc(t.title)}</small>
              </span>
              <span class="badge ok">${esc(age)}</span>
            </button>`;
          }).join('')
        : '<div class="muted" style="padding:12px 4px;font-size:14px">현재 실행·검증 중인 에이전트가 없습니다.</div>';
      openMobActionSheet(`가동 에이전트 (${liveTasks.length})`, body, '', sheetBody => {
        sheetBody.querySelectorAll('[data-mob-live-tid]').forEach(b => b.addEventListener('click', () => {
          const t = state.tasks.find(x => x.task_id === b.dataset.mobLiveTid);
          closeMobActionSheet();
          if (t) openTaskInspector(t);
        }));
      });
    });

    // R04-06: 모바일 선택 모드 토글
    el.querySelector('#btnMobTaskSelect')?.addEventListener('click', () => {
      state.mobTaskSelectMode = !state.mobTaskSelectMode;
      if (!state.mobTaskSelectMode) state.selectedTasks.clear();
      renderTasksView(el);
    });

    // R04-07: 모바일 빠른 과제 추가 토글
    el.querySelector('#btnMobQuickAddToggle')?.addEventListener('click', e => {
      e.stopPropagation();
      state.mobQuickAddOpen = !state.mobQuickAddOpen;
      renderTasksView(el);
      if (state.mobQuickAddOpen) {
        requestAnimationFrame(() => el.querySelector('#kanbanQuickAddInp')?.focus());
      }
    });

    el.querySelector('[data-empty-act="clear-task-facets"]')?.addEventListener('click', () => {
      document.getElementById('btnClearTaskFacets')?.click();
    });
    el.querySelectorAll('#taskModeSwitch button').forEach(b => b.addEventListener('click', () => {
      state.taskViewMode = b.dataset.tmode;
      renderTasksView(el);
    }));
    // WT-01: 데스크톱 필터 서랍 토글 (활성 필터가 있으면 배지가 유지된다)
    el.querySelector('#btnDeskTaskFilters')?.addEventListener('click', () => {
      state.deskTaskFiltersOpen = !state.deskTaskFiltersOpen;
      renderTasksView(el);
    });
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
    el.querySelector('#facetStatus')?.addEventListener('change', e => { f.status = e.target.value; syncUrlHashState(); renderTasksView(el); });
    el.querySelector('#facetArea')?.addEventListener('change', e => { f.area = e.target.value; renderTasksView(el); });
    el.querySelector('#facetHost')?.addEventListener('change', e => { f.host = e.target.value; renderTasksView(el); });
    el.querySelector('#btnFacetMine')?.addEventListener('click', () => { f.mineOnly = !f.mineOnly; syncUrlHashState(); renderTasksView(el); });
    el.querySelector('#btnFacetBlocked')?.addEventListener('click', () => { f.blockedOnly = !f.blockedOnly; renderTasksView(el); });
    el.querySelector('#btnFacetPr')?.addEventListener('click', () => { f.withPrOnly = !f.withPrOnly; renderTasksView(el); });
    el.querySelector('#btnClearTaskFacets')?.addEventListener('click', () => {
      state.taskFacets = { status: '', priority: '', area: '', host: '', blockedOnly: false, withPrOnly: false, mineOnly: false };
      syncUrlHashState();
      renderTasksView(el);
    });
    el.querySelector('#btnAddTaskBoard').addEventListener('click', () => openAddTaskModal(null));

    // R04-10: 모바일 패싯 필터 & 표시 옵션 바텀 시트 (상태, 우선순위, 영역, 장치, 정렬, 컴팩트/빈열접기)
    el.querySelector('#btnMobTaskFilter')?.addEventListener('click', () => {
      const draft = { ...f, sort: prefs.sort, compact: prefs.compact, hideEmpty: prefs.hideEmpty, groupBy: prefs.groupBy };
      const stList = ['', 'queued', 'running', 'verifying', 'verified', 'blocked', 'done', 'human_closed'];
      const prioList = ['', 'P0', 'P1', 'P2', 'P3'];
      const sortList = [
        ['priority', '차단·우선순위'],
        ['updated', '최근 수정'],
        ['due', '마감 임박'],
        ['attempts', '시도 횟수']
      ];
      const renderChips = () => `
        <div class="insp-sec">
          <h4>상태</h4>
          <div style="display:flex;gap:6px;flex-wrap:wrap">
            ${stList.map(st => `<button type="button" class="pf-pill ${draft.status === st ? 'active' : ''}" data-mf-st="${st}">${st ? esc(taskStatusKo(st)) : '전체'}</button>`).join('')}
          </div>
        </div>
        <div class="insp-sec">
          <h4>우선순위</h4>
          <div style="display:flex;gap:6px;flex-wrap:wrap">
            ${prioList.map(pr => `<button type="button" class="pf-pill ${draft.priority === pr ? 'active' : ''}" data-mf-prio="${pr}">${pr || '전체'}</button>`).join('')}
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
          <h4>장치</h4>
          <div style="display:flex;gap:6px;flex-wrap:wrap">
            <button type="button" class="pf-pill ${!draft.host ? 'active' : ''}" data-mf-host="">전체</button>
            ${hostOpts.map(h => `<button type="button" class="pf-pill ${draft.host === h ? 'active' : ''}" data-mf-host="${esc(h)}">${esc(h)}</button>`).join('')}
            <button type="button" class="pf-pill ${draft.host === '__unassigned__' ? 'active' : ''}" data-mf-host="__unassigned__">미배정</button>
          </div>
        </div>
        <div class="insp-sec">
          <h4>정렬 &amp; 표시 설정</h4>
          <div style="display:flex;gap:6px;flex-wrap:wrap">
            ${sortList.map(([k, lbl]) => `<button type="button" class="pf-pill ${draft.sort === k ? 'active' : ''}" data-mf-sort="${k}">${lbl}</button>`).join('')}
          </div>
          <div style="display:flex;gap:6px;flex-wrap:wrap;margin-top:6px">
            <button type="button" class="pf-pill ${draft.mineOnly ? 'active' : ''}" id="mfMine">내 할일 <span class="mono tabular-nums">${mineCount}</span></button>
            <button type="button" class="pf-pill ${draft.blockedOnly ? 'active' : ''}" id="mfBlocked">차단만</button>
            <button type="button" class="pf-pill ${draft.withPrOnly ? 'active' : ''}" id="mfPr">PR·증거 있음</button>
            <button type="button" class="pf-pill ${draft.compact ? 'active' : ''}" id="mfCompact">컴팩트 카드</button>
            <button type="button" class="pf-pill ${draft.hideEmpty ? 'active' : ''}" id="mfHideEmpty">빈 열 접기</button>
          </div>
        </div>
      `;
      const footHtml = `<button type="button" class="btn" id="btnMobFacetReset">초기화</button><button type="button" class="btn primary" id="btnMobFacetApply">적용</button>`;
      const bindSheet = (body, foot) => {
        const refreshBody = () => { body.innerHTML = renderChips(); wireBody(); };
        const wireBody = () => {
          body.querySelectorAll('[data-mf-st]').forEach(b => b.addEventListener('click', () => { draft.status = b.dataset.mfSt; refreshBody(); }));
          body.querySelectorAll('[data-mf-prio]').forEach(b => b.addEventListener('click', () => { draft.priority = b.dataset.mfPrio; refreshBody(); }));
          body.querySelectorAll('[data-mf-area]').forEach(b => b.addEventListener('click', () => { draft.area = b.dataset.mfArea; refreshBody(); }));
          body.querySelectorAll('[data-mf-host]').forEach(b => b.addEventListener('click', () => { draft.host = b.dataset.mfHost; refreshBody(); }));
          body.querySelectorAll('[data-mf-sort]').forEach(b => b.addEventListener('click', () => { draft.sort = b.dataset.mfSort; refreshBody(); }));
          body.querySelector('#mfMine')?.addEventListener('click', () => { draft.mineOnly = !draft.mineOnly; refreshBody(); });
          body.querySelector('#mfBlocked')?.addEventListener('click', () => { draft.blockedOnly = !draft.blockedOnly; refreshBody(); });
          body.querySelector('#mfPr')?.addEventListener('click', () => { draft.withPrOnly = !draft.withPrOnly; refreshBody(); });
          body.querySelector('#mfCompact')?.addEventListener('click', () => { draft.compact = !draft.compact; refreshBody(); });
          body.querySelector('#mfHideEmpty')?.addEventListener('click', () => { draft.hideEmpty = !draft.hideEmpty; refreshBody(); });
        };
        wireBody();
        foot.querySelector('#btnMobFacetReset')?.addEventListener('click', () => {
          state.taskFacets = { status: '', priority: '', area: '', host: '', blockedOnly: false, withPrOnly: false, mineOnly: false };
          try {
            localStorage.setItem('pt.tasks.sort', 'priority');
            localStorage.setItem('pt.tasks.compact', '0');
            localStorage.setItem('pt.kanban.hideEmpty', '0');
          } catch {}
          closeMobActionSheet();
          renderTasksView(el);
        });
        foot.querySelector('#btnMobFacetApply')?.addEventListener('click', () => {
          state.taskFacets = { status: draft.status, priority: draft.priority, area: draft.area, host: draft.host, blockedOnly: draft.blockedOnly, withPrOnly: draft.withPrOnly, mineOnly: Boolean(draft.mineOnly) };
          try {
            localStorage.setItem('pt.tasks.sort', draft.sort);
            localStorage.setItem('pt.tasks.compact', draft.compact ? '1' : '0');
            localStorage.setItem('pt.kanban.hideEmpty', draft.hideEmpty ? '1' : '0');
          } catch {}
          closeMobActionSheet();
          renderTasksView(el);
        });
      };
      openMobActionSheet('할일 필터 · 정렬 · 표시', renderChips(), footHtml, bindSheet);
    });

    // R05-02: 칸반 모바일 상태 점프 필 & 스크롤 동기화
    const kanbanWrap = el.querySelector('#kanbanColsWrap');
    const kanbanPills = el.querySelectorAll('#mobKanbanPills [data-mob-kcol]');
    if (kanbanWrap && kanbanPills.length) {
      kanbanPills.forEach(pill => pill.addEventListener('click', () => {
        const key = pill.dataset.mobKcol;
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
      }, { passive: true });
    }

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
      e.stopPropagation();
      const t = (state.tasks || []).find(x => x.task_id === b.dataset.tcBlockreason);
      if (t) openTaskInspector(t, { focusTimeline: true });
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
          const t = state.tasks.find(x => x.task_id === tid);
          if (t) openTaskInspector(t);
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
      const body = `<div class="f-group"><label class="f-label" for="wipLimInp">${esc(colKey)} 열 소프트 WIP 한도 (0 = 무제한)</label><input id="wipLimInp" class="f-input" type="number" min="0" max="99" value="${cur}"></div>`;
      openModal('칸반 WIP 한도 설정', body, async () => {
        const val = Math.max(0, Math.min(99, Number(document.getElementById('wipLimInp')?.value || 0)));
        const nextWip = { ...prefs.wip, [colKey]: val };
        try { localStorage.setItem('pt.kanban.wip', JSON.stringify(nextWip)); } catch {}
        closeModal();
        renderTasksView(el);
        toast(`${colKey} WIP 한도: ${val || '무제한'}`, 'ok');
      });
    }));

    // 인라인 빠른 과제 추가 (승인된 area_id 자동 바인딩)
    el.querySelector('#kanbanQuickAddForm')?.addEventListener('submit', async e => {
      e.preventDefault();
      const inp = el.querySelector('#kanbanQuickAddInp');
      const title = (inp?.value || '').trim();
      if (!title) return;
      const pid = activeProjectIdFallback();
      const projAreas = (state.areas || []).filter(a => !pid || a.project_id === pid);
      const areaId = (f.area && projAreas.some(a => a.area_id === f.area && a.approved_by))
        ? f.area
        : (projAreas.find(a => a.approved_by)?.area_id || state.areas.find(a => a.approved_by)?.area_id || '');
      if (!areaId) {
        toast('먼저 승인된 영역을 1개 이상 준비하세요.', 'err', {
          label: '영역 추가하기',
          onClick: () => openAddAreaModal()
        });
        return;
      }
      try {
        await api('/api/tasks', {
          method: 'POST',
          body: JSON.stringify({
            project_id: pid,
            milestone_id: state.milestoneId || (state.overview?.milestones?.[0]?.milestone_id || ''),
            area_id: areaId,
            title,
            priority: 'P1',
          }),
        });
        inp.value = '';
        toast(`과제 "${title}" 추가됨`, 'ok');
        await refreshAll();
      } catch (err) { toast(err.message, 'err'); }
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
      const batchUndoId = commitUndoBatch(`일괄 상태 변경(${taskStatusKo(targetSt)})`, batchItems);
      state.selectedTasks.clear();
      const skipTxt = skippedUnassigned ? ` · 담당 미정 ${skippedUnassigned}건 제외(누가 할지 먼저 정해 주세요)` : '';
      toast(`일괄 전이(${taskStatusKo(targetSt)}): 성공 ${ok}건${fail ? ` · 불가 ${fail}건` : ''}${skipTxt}`, (fail || skippedUnassigned) ? 'info' : 'ok', undoToastAction(batchUndoId));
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
      const batchUndoId = commitUndoBatch(`일괄 ${label}`, batchItems);
      state.selectedTasks.clear();
      toast(`일괄 ${label}: 성공 ${ok}건${fail ? ` · 불가 ${fail}건` : ''}`, fail ? 'info' : 'ok', undoToastAction(batchUndoId));
      await refreshAll();
    };
    el.querySelector('#selBulkPriority')?.addEventListener('change', async e => {
      if (!e.target.value) return;
      await runPlnBulkPatch({ priority: e.target.value }, `우선순위(${e.target.value})`);
    });
    el.querySelector('#selBulkAssignee')?.addEventListener('change', async e => {
      if (e.target.value === '__none__') return;
      await runPlnBulkPatch(buildAssigneePatchPayload(e.target.value), '담당자 변경');
    });
    el.querySelector('#selBulkMilestone')?.addEventListener('change', async e => {
      if (e.target.value === '__none__') return;
      await runPlnBulkPatch({ milestone_id: e.target.value }, '마일스톤 이동');
    });
    el.querySelector('#tblQuickAddForm')?.addEventListener('submit', async e => {
      e.preventDefault();
      const inp = el.querySelector('#tblQuickAddInp');
      const title = (inp?.value || '').trim();
      if (!title) return;
      const pid = activeProjectIdFallback();
      const projAreas = (state.areas || []).filter(a => !pid || a.project_id === pid);
      const areaId = (f.area && projAreas.some(a => a.area_id === f.area && a.approved_by))
        ? f.area
        : (projAreas.find(a => a.approved_by)?.area_id || state.areas.find(a => a.approved_by)?.area_id || '');
      if (!areaId) { toast('먼저 승인된 영역을 1개 이상 준비하세요.', 'err'); return; }
      try {
        await api('/api/tasks', {
          method: 'POST',
          body: JSON.stringify({
            project_id: pid,
            milestone_id: state.milestoneId || (state.overview?.milestones?.[0]?.milestone_id || ''),
            area_id: areaId,
            title,
            priority: f.priority || 'P1',
          }),
        });
        inp.value = '';
        toast(`과제 "${title}" 추가됨`, 'ok');
        await refreshAll();
      } catch (err) { toast(err.message || String(err), 'err'); }
    });
    el.querySelectorAll('[data-kdx-lc-st]').forEach(b => b.addEventListener('click', () => {
      const st = b.dataset.kdxLcSt;
      f.status = f.status === st ? '' : st;
      syncUrlHashState();
      renderTasksView(el);
    }));
    el.querySelectorAll('[data-kdx-lc-host]').forEach(b => b.addEventListener('click', () => {
      const h = b.dataset.kdxLcHost;
      f.host = f.host === h ? '' : h;
      renderTasksView(el);
    }));
    el.querySelector('#btnTaskCols')?.addEventListener('click', e => {
      e.stopPropagation();
      const prev = document.getElementById('plnColPop');
      if (prev) { prev.remove(); return; }
      const rect = e.currentTarget.getBoundingClientRect();
      const labels = [['id','ID'],['assignee','장치·담당'],['area','영역/브랜치'],['priority','우선순위'],['status','상태'],['pr','PR'],['due','기한']];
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
        window.addEventListener('keydown', ev => { if (ev.key === 'Escape') closePop(); }, { signal: ac.signal });
      }, 0);
    });
    el.querySelectorAll('[data-pln-preset]').forEach(b => b.addEventListener('click', () => {
      const k = b.dataset.plnPreset;
      if (k === 'blocked') f.blockedOnly = !f.blockedOnly;
      else if (k === 'with_pr') f.withPrOnly = !f.withPrOnly;
      else if (k === 'running') f.status = f.status === 'running' ? '' : 'running';
      syncUrlHashState();
      renderTasksView(el);
    }));
    el.querySelectorAll('[data-pln-sv-idx]').forEach(b => b.addEventListener('click', () => {
      const idx = Number(b.dataset.plnSvIdx);
      const sideBtn = document.querySelector(`[data-apply-view="${idx}"]`);
      if (sideBtn) sideBtn.click();
    }));
    el.querySelector('#btnPlnSaveView')?.addEventListener('click', () => {
      document.getElementById('btnSaveCurrentView')?.click();
    });

    // 카드 호버 퀵액션 (다음 단계 전이 · ID 복사)
    el.querySelectorAll('[data-tc-adv]').forEach(b => b.addEventListener('click', async e => {
      e.stopPropagation();
      const id = b.dataset.tcAdv, st = b.dataset.tcNext;
      const tk = (state.tasks || []).find(x => x.task_id === id) || { task_id: id };
      try {
        const r = await transitionTaskWithAssigneeGuard(tk, st, {
          onSuccess: async res => {
            if (st !== 'blocked' && st !== 'failed') {
              const localTask = (state.tasks || []).find(x => x.task_id === id);
              if (localTask) localTask.block_reason = null;
            }
            toast(`${fmtHumanId(id, 'task')} → ${taskStatusKo(st)} 전이됨`, 'ok', undoToastAction(res?._undoEntryId));
            await refreshAll();
          }
        });
        if (r && r.prompted) return;
      } catch (err) { toast(err.message, 'err'); }
    }));
    el.querySelectorAll('[data-tc-copy]').forEach(b => b.addEventListener('click', async e => {
      e.stopPropagation();
      try { await navigator.clipboard.writeText(b.dataset.tcCopy); toast(`${b.dataset.tcCopy} 복사됨`, 'ok'); }
      catch { toast(b.dataset.tcCopy, 'info'); }
    }));

    // 칸반 드래그앤드롭 상태 전이
    el.querySelectorAll('.task-card[draggable="true"]').forEach(card => {
      card.addEventListener('dragstart', e => {
        card.classList.add('dragging');
        e.dataTransfer.setData('text/plain', card.dataset.taskId || '');
      });
      card.addEventListener('dragend', () => card.classList.remove('dragging'));
    });
    el.querySelectorAll('.kanban-col[data-drop-col]').forEach(col => {
      col.addEventListener('dragover', e => { e.preventDefault(); col.classList.add('drop-over'); });
      col.addEventListener('dragleave', () => col.classList.remove('drop-over'));
      col.addEventListener('drop', async e => {
        e.preventDefault();
        col.classList.remove('drop-over');
        const tid = e.dataTransfer.getData('text/plain');
        const targetSt = col.dataset.dropCol;
        if (!tid || !targetSt) return;
        const tk = (state.tasks || []).find(x => x.task_id === tid) || { task_id: tid };
        try {
          const r = await transitionTaskWithAssigneeGuard(tk, targetSt, {
            onSuccess: async res => {
              toast(`${fmtHumanId(tid, 'task')} → ${taskStatusKo(targetSt)} 이동됨`, 'ok', undoToastAction(res?._undoEntryId));
              await refreshAll();
            }
          });
          if (r && r.prompted) return;
        } catch (err) { toast(`전이 불가: ${err.message}`, 'err'); }
      });
    });

    el.querySelectorAll('[data-task-id]').forEach(c => c.addEventListener('click', e => {
      if (e.target.closest('button, input')) return;
      const t = state.tasks.find(x => x.task_id === c.dataset.taskId);
      if (t) { openTaskInspector(t); renderTasksView(el); }
    }));
    }, { resetTop: changedMode });
  }
