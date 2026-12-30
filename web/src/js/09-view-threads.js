
  // =========================================================
  // 뷰 ⑤ 결정·논의 & 뷰 ⑥ 팀원·장치 (모노라인 SVG 토폴로지)
  // =========================================================
  function impactBadgesHtml(item) {
    const tags = new Set();
    if (item.milestone_id) tags.add(`마일스톤 ${item.milestone_id}`);
    const areas = resolveAreaNames(item);
    if (areas.length) tags.add(`영역: ${areas.join(' ↔ ')}`);
    if (item.task_id) {
      const tObj = (state.tasks || []).find(t => t && t.task_id === item.task_id);
      tags.add(tObj && tObj.title ? `할일 · ${truncText(tObj.title, 24)}` : '관련 할일');
    }
    if (item.task_pr_number) tags.add(`PR #${item.task_pr_number}`);
    if (item.severity === 'critical') tags.add('승인 필수');
    return Array.from(tags).map(t => `<span class="badge ${t === '승인 필수' ? 'danger' : ''}">${esc(t)}</span>`).join('');
  }

  // TEAM-03: 결정 카드 유형 배지(한글 라벨) + 신규 인박스 관문 카드의 액션/안내
  function decisionKindBadgeHtml(it) {
    const cls = it.severity === 'critical' ? 'danger' : it.lane === 'resolved' ? 'ok' : 'warn';
    return `<span class="badge ${cls}">${esc(uxiThreadKindLabel(it.kind))}</span>`;
  }

  function renderLinkUnconfirmedMetaHtml(ib) {
    const meta = (ib && ib.meta && typeof ib.meta === 'object') ? ib.meta : {};
    const taskId = String(meta.task_id || ib?.ref_id || '').trim();
    const taskTitle = String(meta.task_title || taskId || '—').trim();
    const reporterHostId = String(meta.reporter_host_id || '').trim();
    const targetHead = String(meta.target_head || '').trim();
    const shortHead = targetHead ? targetHead.slice(0, 7) : '';
    const forkId = String(meta.fork_id || '').trim();
    const areaLabel = String(meta.area_label || ib?.area_name || '').trim();
    return `<div class="hm-link-meta">
      <span class="hm-link-field"><b>할일 이름</b> ${esc(taskTitle)}${areaLabel ? ` <span class="muted">(${esc(areaLabel)})</span>` : ''}</span>
      <span class="hm-link-field"><b>보낸 컴퓨터</b> ${esc(reporterHostId || '—')}</span>
      <span class="hm-link-field"><b>커밋</b> ${targetHead ? `<code class="hm-link-code tabular-nums" title="${esc(targetHead)}">${esc(shortHead)}</code>` : '—'}</span>
      <span class="hm-link-field"><b>fork_id</b> <code class="hm-link-code">${esc(forkId || '—')}</code></span>
    </div>`;
  }

  function renderLinkConflictMetaHtml(ib) {
    const meta = (ib && ib.meta && typeof ib.meta === 'object') ? ib.meta : {};
    const forkId = String(meta.fork_id || '').trim();
    const rawIds = Array.isArray(meta.conflicting_task_ids) ? meta.conflicting_task_ids : [];
    const conflictingTaskIds = Array.from(new Set(rawIds.map(x => String(x || '').trim()).filter(Boolean)));
    return `<div class="hm-link-meta is-conflict" role="note">
      <span class="hm-link-field"><b>fork_id</b> <code class="hm-link-code">${esc(forkId || '—')}</code></span>
      <span class="hm-link-field"><b>충돌 할일</b> ${conflictingTaskIds.length
        ? conflictingTaskIds.map(cid => `<button type="button" class="hm-link-task-link tabular-nums" data-link-jump-task="${esc(cid)}">${esc(cid)}</button>`).join(' ')
        : '—'}</span>
    </div>`;
  }

  function renderLinkUnconfirmedActionsHtml(ib, headingText) {
    const meta = (ib && ib.meta && typeof ib.meta === 'object') ? ib.meta : {};
    const taskId = String(meta.task_id || ib?.ref_id || '').trim();
    const evidenceId = String(meta.evidence_id || ib?.evidence_id || '').trim();
    const labelPrefix = String(headingText || ib?.title || '통과 연결 확인').trim();
    return `<div class="thr-card-acts uxi-link-bar-acts">
      <button type="button" class="btn xs primary" data-link-confirm="1" data-task-id="${esc(taskId)}" data-evidence-id="${esc(evidenceId)}" aria-label="${esc(`${labelPrefix} — 이 할일의 통과가 맞아요`)}">이 할일의 통과가 맞아요</button>
      <button type="button" class="btn xs" data-link-dismiss="1" data-task-id="${esc(taskId)}" data-evidence-id="${esc(evidenceId)}" aria-label="${esc(`${labelPrefix} — 아니에요`)}">아니에요</button>
    </div>
    <div class="hm-row-err" role="alert" hidden></div>`;
  }

  // [8-02] 제안 / 새 영역 "안 할래요" 헬퍼 & [8-06] 탭 유지 인스펙터 열기
  function loadRejectedAreasLocal() {
    if (typeof hmGetRejectedAreasMap === 'function') return hmGetRejectedAreasMap();
    try {
      const raw = localStorage.getItem('pt.areas.rejected');
      const parsed = raw ? JSON.parse(raw) : {};
      return (parsed && typeof parsed === 'object' && !Array.isArray(parsed)) ? parsed : {};
    } catch { return {}; }
  }

  function saveRejectedAreaLocal(areaId, reason = '') {
    const id = String(areaId || '').trim();
    if (!id) return;
    const map = { ...loadRejectedAreasLocal() };
    map[id] = { reason: String(reason || '').trim(), at: Date.now() };
    try { localStorage.setItem('pt.areas.rejected', JSON.stringify(map)); } catch {}
  }

  function clearRejectedAreaLocal(areaId) {
    const id = String(areaId || '').trim();
    if (!id) return;
    const map = { ...loadRejectedAreasLocal() };
    if (Object.prototype.hasOwnProperty.call(map, id)) {
      delete map[id];
      try { localStorage.setItem('pt.areas.rejected', JSON.stringify(map)); } catch {}
    }
  }

  function isEndpointMissingError(err) {
    const st = err && (err.status || err.statusCode);
    return st === 404 || st === 405;
  }

  async function restoreAreaProposal(areaId, areaName = '', opts = {}) {
    const id = String(areaId || '').trim();
    if (!id) throw new Error('영역 정보를 찾을 수 없어요.');
    try {
      await api(`/api/areas/${encodeURIComponent(id)}/restore`, {
        method: 'POST',
        body: JSON.stringify({}),
      });
    } catch (err) {
      if (!isEndpointMissingError(err)) throw err;
    }
    clearRejectedAreaLocal(id);
    if (!opts.silent) {
      const label = areaName || ((state.areas || []).find(a => a && a.area_id === id)?.name) || '새 영역';
      toast(`${label}을(를) 다시 승인 후보에 올렸어요.`, 'ok');
      await refreshAll();
    }
  }

  async function rejectAreaProposal(areaId, reason = '', areaName = '') {
    const id = String(areaId || '').trim();
    if (!id) throw new Error('영역 정보를 찾을 수 없어요.');
    const trimmedReason = String(reason || '').trim();
    const payload = trimmedReason ? { reason: trimmedReason } : {};
    let usedFallback = false;
    try {
      await api(`/api/areas/${encodeURIComponent(id)}/reject`, {
        method: 'POST',
        body: JSON.stringify(payload),
      });
      clearRejectedAreaLocal(id);
    } catch (err) {
      if (isEndpointMissingError(err)) {
        usedFallback = true;
        saveRejectedAreaLocal(id, trimmedReason);
      } else {
        throw err;
      }
    }
    const label = areaName || ((state.areas || []).find(a => a && a.area_id === id)?.name) || '새 영역';
    toast(`${label}을(를) 받지 않기로 했어요.`, 'ok', {
      label: '되돌리기',
      onClick: async () => {
        if (usedFallback) {
          clearRejectedAreaLocal(id);
          toast(`${label}을(를) 다시 승인 후보에 올렸어요.`, 'ok');
          await refreshAll();
        } else {
          await restoreAreaProposal(id, label);
        }
      }
    });
    await refreshAll();
  }

  async function rejectTaskProposal(taskId, reason = '', taskTitle = '') {
    const id = String(taskId || '').trim();
    if (!id) throw new Error('제안 정보를 찾을 수 없어요.');
    const closeReason = String(reason || '').trim() || '제안을 받지 않았어요';
    const r = await api(`/api/tasks/${encodeURIComponent(id)}/transition`, {
      method: 'POST',
      body: JSON.stringify({ status: 'cancelled', actor: 'human', close_reason: closeReason }),
    });
    const label = taskTitle || ((state.tasks || []).find(t => t && t.task_id === id)?.title) || '제안';
    toast(`'${truncText(label, 24)}' 제안을 받지 않기로 했어요 · 목록에서 뺐어요.`, 'ok', undoToastAction(r?._undoEntryId));
    await refreshAll();
  }

  // [8-04] / [8-05] / [8-07]: 확인할 일 질문형 인박스 · 보류(나중에) · 인라인 선택 · 결과 토스트
  const INBOX_SNOOZE_KEY = 'pt.inbox.snoozed';

  function loadInboxSnoozedLocal(nowMs = Date.now()) {
    if (typeof hmGetInboxSnoozedMap === 'function') return hmGetInboxSnoozedMap(null, nowMs);
    let parsed = {};
    try {
      const raw = localStorage.getItem(INBOX_SNOOZE_KEY);
      parsed = raw ? JSON.parse(raw) : {};
    } catch { parsed = {}; }
    const out = {};
    let pruned = false;
    if (parsed && typeof parsed === 'object' && !Array.isArray(parsed)) {
      Object.keys(parsed).forEach(k => {
        const exp = Number(parsed[k]);
        if (k && Number.isFinite(exp) && exp > nowMs) out[k] = exp;
        else pruned = true;
      });
    }
    if (pruned) {
      try { localStorage.setItem(INBOX_SNOOZE_KEY, JSON.stringify(out)); } catch {}
    }
    return out;
  }

  function saveInboxSnoozedLocal(map) {
    try { localStorage.setItem(INBOX_SNOOZE_KEY, JSON.stringify(map || {})); } catch {}
  }

  function computeInboxSnoozeExpiry(preset, nowMs = Date.now()) {
    const now = new Date(nowMs);
    if (preset === '1h') return nowMs + 3600000;
    if (preset === 'tomorrow') {
      const d = new Date(now.getFullYear(), now.getMonth(), now.getDate() + 1, 9, 0, 0, 0);
      return d.getTime();
    }
    if (preset === 'next_week') {
      const day = now.getDay(); // 0=Sun..6=Sat
      const daysUntilMon = ((8 - day) % 7) || 7;
      const d = new Date(now.getFullYear(), now.getMonth(), now.getDate() + daysUntilMon, 9, 0, 0, 0);
      return d.getTime();
    }
    return nowMs + 3600000;
  }

  function formatSnoozeUntilKo(ms) {
    const n = Number(ms);
    if (!Number.isFinite(n) || n <= 0) return '';
    const d = new Date(n);
    const now = new Date();
    const hh = String(d.getHours()).padStart(2, '0');
    const mm = String(d.getMinutes()).padStart(2, '0');
    if (d.getFullYear() === now.getFullYear() && d.getMonth() === now.getMonth() && d.getDate() === now.getDate()) {
      return `오늘 ${hh}:${mm}까지`;
    }
    const tom = new Date(now.getFullYear(), now.getMonth(), now.getDate() + 1);
    if (d.getFullYear() === tom.getFullYear() && d.getMonth() === tom.getMonth() && d.getDate() === tom.getDate()) {
      return `내일 ${hh}:${mm}까지`;
    }
    return `${d.getMonth() + 1}월 ${d.getDate()}일 ${hh}:${mm}까지`;
  }

  function syncInboxActionableBadges(actionableCount) {
    const cnt = Math.max(0, Number.isFinite(Number(actionableCount)) ? Math.floor(Number(actionableCount)) : 0);
    const tThr = document.getElementById('tabThreadBadge');
    if (tThr) {
      tThr.textContent = String(cnt);
      tThr.className = `ft-badge ${cnt === 0 ? 'zero' : ''}`;
    }
    const topAlert = document.getElementById('topAlertCount');
    if (topAlert) topAlert.textContent = String(cnt);
    const alertChip = document.getElementById('topAlertChip');
    if (alertChip) alertChip.className = `status-chip ${cnt > 0 ? 'warn' : 'is-zero-quiet'}`;
  }

  function countLinkedTasksForThread(threadId) {
    const tid = String(threadId || '').trim();
    if (!tid) return 0;
    const thr = (state.threads || []).find(t => t && t.thread_id === tid);
    const ids = new Set();
    if (thr && thr.task_id) ids.add(String(thr.task_id).trim());
    if (thr && thr.related_tasks) {
      parseList(thr.related_tasks).forEach(x => { const s = String(x || '').trim(); if (s) ids.add(s); });
    }
    return ids.size;
  }

  async function resolveThreadWithFeedback(threadId, payload, choiceLabel = '') {
    const tid = String(threadId || '').trim();
    if (!tid) throw new Error('결정 항목을 찾을 수 없어요.');
    const prevThr = (state.threads || []).find(x => x && x.thread_id === tid) || null;
    const prevStatus = (prevThr && prevThr.status) || 'needs_human';
    const prevWaitingOn = (prevThr && prevThr.waiting_on) || 'human';
    const prevResolution = (prevThr && prevThr.resolution) || null;
    await api(`/api/threads/${encodeURIComponent(tid)}/resolve`, {
      method: 'POST',
      body: JSON.stringify(payload),
    });
    const relCnt = countLinkedTasksForThread(tid);
    const msg = relCnt > 0
      ? `결정을 확정했어요 · 관련 할일 ${relCnt}건에 반영`
      : (choiceLabel ? `결정을 확정했어요 · '${truncText(choiceLabel, 22)}' 선택` : '결정을 확정했어요');
    toast(msg, 'ok', {
      label: '되돌리기',
      onClick: async () => {
        try {
          await api(`/api/threads/${encodeURIComponent(tid)}`, {
            method: 'PATCH',
            body: JSON.stringify({ status: prevStatus, waiting_on: prevWaitingOn, resolution: prevResolution }),
          });
          await ensureThreadDetail(tid, true);
          toast('결정을 다시 열었어요.', 'info');
          await refreshAll();
        } catch (err) {
          toast((err && err.message) || '되돌리지 못했어요.', 'err');
        }
      },
    });
  }

  function extractInlineChoicesForInboxRow(row) {
    if (!row || row.category !== 'decision' || row.waitingOnOthers) return [];
    if (row.irreversible) return [];
    const tid = String(row.targetId || '').trim();
    const thr = tid ? (state.threads || []).find(x => x && x.thread_id === tid) : null;
    if (thr) {
      if (String(thr.severity || '').toLowerCase() === 'critical') return [];
      if (String(thr.merge_danger_door || '').toLowerCase() === 'one-way') return [];
    }
    const rawOpts = Array.isArray(row.options) && row.options.length
      ? row.options
      : (typeof parseThreadOptions === 'function' && thr ? parseThreadOptions(thr) : []);
    if (!rawOpts.length || rawOpts.length > 3) return [];
    const irrRe = /(?:삭제|해지|배포|초기화|영구|되돌릴\s*수\s*없|파기|철회|delete|drop|reset|revoke|deploy|irreversible|one-way|force|destroy|purge)/i;
    if (thr && irrRe.test(String(thr.title || ''))) return [];
    const ok = rawOpts.every(o => o && o.label && o.label.length <= 22 && !irrRe.test(`${o.label} ${o.detail || ''}`));
    return ok ? rawOpts : [];
  }

  function renderDecisionInboxListHtml(rows, opts = {}) {
    const list = Array.isArray(rows) ? rows : [];
    const listId = opts.id ? ` id="${esc(opts.id)}"` : '';
    const isSnoozedList = Boolean(opts.isSnoozed);
    const isWaitingList = Boolean(opts.isWaiting);
    const resolveConflictTitle = cid => {
      const hit = (state.tasks || []).find(t => t && t.task_id === cid);
      return (hit && hit.title) ? hit.title : cid;
    };
    return `<div class="hm-inbox-list"${listId}>
      ${list.map((row, idx) => {
        const refKind = row.targetType === 'inflight' ? 'pr' : (row.targetType || 'task');
        const refId = String(row.targetId || '').trim();
        const inboxKindAttr = row.actions[0]?.inboxKind || (row.linkMeta ? 'link_unconfirmed' : (row.conflictMeta ? 'link_conflict' : ''));
        const inlineChoices = (!isSnoozedList && !isWaitingList) ? extractInlineChoicesForInboxRow(row) : [];
        const detailHtml = row.linkMeta
          ? `<div class="hm-link-meta">
              <span class="hm-link-field"><b>할일</b> ${row.linkMeta.taskId ? refHtml({ kind: 'task', id: row.linkMeta.taskId, label: row.linkMeta.taskTitle || '할일', cls: 'hm-link-task-link' }) : esc(row.linkMeta.taskTitle || '—')}${row.linkMeta.areaLabel ? ` <span class="muted">(${esc(row.linkMeta.areaLabel)})</span>` : ''}</span>
              <span class="hm-link-field"><b>보낸 컴퓨터</b> ${row.linkMeta.reporterHostId ? refHtml({ kind: 'device', id: row.linkMeta.reporterHostId, label: row.linkMeta.reporterHostId, cls: 'hm-link-task-link' }) : '—'}</span>
              <span class="hm-link-field"><b>커밋</b> ${row.linkMeta.targetHead ? `<code class="hm-link-code tabular-nums" title="${esc(row.linkMeta.targetHead)}">${esc(row.linkMeta.shortHead)}</code>` : '—'}</span>
              <span class="hm-link-field"><b>fork_id</b> <code class="hm-link-code">${esc(row.linkMeta.forkId || '—')}</code></span>
            </div>`
          : row.conflictMeta
            ? `<div class="hm-link-meta is-conflict">
                <span class="hm-link-field"><b>fork_id</b> <code class="hm-link-code">${esc(row.conflictMeta.forkId || '—')}</code></span>
                <span class="hm-link-field"><b>충돌 할일</b> ${row.conflictMeta.conflictingTaskIds.length
                  ? row.conflictMeta.conflictingTaskIds.map(cid => refHtml({ kind: 'task', id: cid, label: resolveConflictTitle(cid), cls: 'hm-link-task-link' })).join(' ')
                  : '—'}</span>
              </div>`
            : (refId
              ? `<button type="button" class="btn xs ghost hm-inbox-reason pt-ref-block" data-ref="${esc(`${refKind}:${refId}`)}" style="padding:0;border:0;background:transparent;text-align:left;justify-content:flex-start;font-weight:400;color:var(--soft);min-height:0;height:auto">${esc(row.reason)}</button>`
              : `<div class="hm-inbox-reason" data-noref="no-target" style="font-weight:400;color:var(--soft)">${esc(row.reason)}</div>`);
        const areasList = Array.isArray(row.areas) ? row.areas.filter(Boolean) : [];
        const metaChips = [];
        if (areasList.length >= 2) metaChips.push(`<span class="badge" data-noref="impact-summary">영향: ${esc(areasList.join(', '))}</span>`);
        else if (areasList.length === 1) {
          const aName = areasList[0];
          const realArea = (aName === '공용' || aName === '공통') ? null : (state.areas || []).find(x => x && (x.area_id === aName || x.name === aName));
          if (realArea) metaChips.push(refHtml({ kind: 'area', id: realArea.area_id, label: aName, cls: 'badge' }));
          else metaChips.push(`<span class="badge" data-noref="${esc(aName)}">${esc(aName)}</span>`);
        }
        if (isSnoozedList && row.snoozedUntil) {
          metaChips.push(`<span class="badge" data-noref="snooze-until">${esc(formatSnoozeUntilKo(row.snoozedUntil))}</span>`);
        } else if (row.waitAgeLabel) {
          metaChips.push(`<span class="muted tabular-nums" data-noref="wait-age" style="font-size:11px">${esc(row.waitAgeLabel)}</span>`);
        }
        const titleHtml = refId
          ? `<button type="button" class="btn xs ghost hm-inbox-title pt-ref-title" data-ref="${esc(`${refKind}:${refId}`)}" title="${esc(row.title)} 열기" style="padding:0;border:0;background:transparent;text-align:left;justify-content:flex-start;font-weight:700;color:var(--text);min-height:0;height:auto;max-width:100%">${esc(row.title)}</button>`
          : `<div class="hm-inbox-title" title="${esc(row.title)}" data-noref="no-target" style="font-weight:700;color:var(--text)">${esc(row.title)}</div>`;
        const inlineChoicesHtml = inlineChoices.length
          ? `<div class="dec-inline-choices" role="group" aria-label="${esc(`${row.title} 바로 선택`)}" style="display:flex;gap:6px;flex-wrap:wrap;margin-top:6px">
              ${inlineChoices.map(o => `<button type="button" class="btn sm${o.recommended ? ' primary' : ''}" data-dec-inline-opt="${esc(o.id)}" data-dec-opt-label="${esc(o.label)}" data-dec-thread-id="${esc(refId)}" title="${esc(o.detail || o.label)}">${esc(o.label)}${o.recommended ? ' · 추천' : ''}</button>`).join('')}
            </div>`
          : '';
        const actionBtnsHtml = isSnoozedList
          ? `<button type="button" class="btn sm" data-dec-unsnooze="${esc(row.key)}">지금 보기</button>`
          : `${row.actions.map(act => {
              const useDecAct = act.action === 'approve' || act.action === 'close' || act.action === 'approve_member_done';
              const attrName = useDecAct ? 'data-dec-act' : 'data-hm-act';
              if (inlineChoices.length && act.action === 'decide') {
                return `<button type="button" class="btn sm ghost" ${attrName}="${esc(act.action)}" data-hm-target-type="${esc(act.targetType)}" data-hm-target-id="${esc(act.targetId)}" data-hm-evidence-id="${esc(act.evidenceId || '')}" data-hm-inbox-kind="${esc(act.inboxKind || '')}" data-hm-proj="${esc(row.projectId || '')}">자세히</button>`;
              }
              return `<button type="button" class="btn sm ${act.primary ? 'primary' : ''}" ${attrName}="${esc(act.action)}" data-hm-target-type="${esc(act.targetType)}" data-hm-target-id="${esc(act.targetId)}" data-hm-evidence-id="${esc(act.evidenceId || '')}" data-hm-inbox-kind="${esc(act.inboxKind || '')}" data-hm-proj="${esc(row.projectId || '')}" aria-label="${esc(`${row.title} ${act.label}`)}">${esc(act.label)}</button>`;
            }).join('')}
            <div class="dec-snooze-wrap" style="position:relative;display:inline-flex">
              <button type="button" class="btn sm ghost" data-dec-snooze-btn="${esc(row.key)}" aria-haspopup="menu" aria-expanded="false" aria-label="${esc(`${row.title} 나중에 보기`)}">나중에</button>
              <div class="dec-snooze-menu" role="menu" aria-label="언제 다시 볼까요?" hidden style="position:absolute;right:0;top:calc(100% + 4px);z-index:40;min-width:132px;background:var(--panel, var(--surface));border:1px solid var(--border);border-radius:8px;padding:4px;box-shadow:0 8px 24px rgba(0,0,0,0.16);display:flex;flex-direction:column;gap:2px">
                <button type="button" class="btn sm ghost" role="menuitem" data-dec-snooze-pick="1h" data-dec-snooze-key="${esc(row.key)}" style="justify-content:flex-start;width:100%">1시간 뒤</button>
                <button type="button" class="btn sm ghost" role="menuitem" data-dec-snooze-pick="tomorrow" data-dec-snooze-key="${esc(row.key)}" style="justify-content:flex-start;width:100%">내일 아침</button>
                <button type="button" class="btn sm ghost" role="menuitem" data-dec-snooze-pick="next_week" data-dec-snooze-key="${esc(row.key)}" style="justify-content:flex-start;width:100%">다음 주</button>
              </div>
            </div>`;
        return `
        <div class="hm-inbox-item" data-hm-row="${idx}" data-hm-key="${esc(row.key)}" data-hm-target-id="${esc(refId)}" data-hm-target-type="${esc(row.targetType)}" data-hm-inbox-kind="${esc(inboxKindAttr)}">
          <div class="hm-inbox-row"${isWaitingList ? ' style="opacity:0.78"' : ''}>
            <span class="hm-kind-pill tone-${esc(isWaitingList ? 'muted' : row.tone)}" data-noref="status-label">${esc(row.kindLabel)}</span>
            <div class="hm-inbox-copy">
              ${titleHtml}
              ${detailHtml}
              ${metaChips.length ? `<div class="hm-inbox-meta" style="display:flex;gap:6px;flex-wrap:wrap;align-items:center;margin-top:4px">${metaChips.join('')}</div>` : ''}
              ${inlineChoicesHtml}
            </div>
            <div class="hm-inbox-acts">${actionBtnsHtml}</div>
          </div>
          <div class="hm-inline-slot" hidden></div>
          <div class="hm-row-err" role="alert" hidden></div>
        </div>`;
      }).join('')}
    </div>`;
  }

  function bindDecisionInboxEnhancements(el) {
    if (!el) return;
    const closeAllSnoozeMenus = (restoreBtn = null) => {
      el.querySelectorAll('.dec-snooze-menu').forEach(m => { m.hidden = true; });
      el.querySelectorAll('[data-dec-snooze-btn]').forEach(b => b.setAttribute('aria-expanded', 'false'));
      if (restoreBtn && restoreBtn.isConnected) {
        try { restoreBtn.focus(); } catch {}
      }
    };

    // 1. Toggle snooze menu per row
    el.querySelectorAll('[data-dec-snooze-btn]').forEach(btn => btn.addEventListener('click', e => {
      e.preventDefault();
      e.stopPropagation();
      const wrap = btn.closest('.dec-snooze-wrap');
      const menu = wrap ? wrap.querySelector('.dec-snooze-menu') : null;
      if (!menu) return;
      const wasOpen = !menu.hidden;
      closeAllSnoozeMenus();
      if (!wasOpen) {
        menu.hidden = false;
        btn.setAttribute('aria-expanded', 'true');
        menu.querySelector('[role="menuitem"]')?.focus();
      }
    }));
    el.querySelectorAll('.dec-snooze-menu').forEach(menu => menu.addEventListener('keydown', e => {
      if (e.key === 'Escape') {
        e.preventDefault();
        e.stopPropagation();
        const trigger = menu.closest('.dec-snooze-wrap')?.querySelector('[data-dec-snooze-btn]');
        closeAllSnoozeMenus(trigger);
      }
    }));
    if (!el._decSnoozeOutsideBound) {
      el._decSnoozeOutsideBound = true;
      document.addEventListener('click', ev => {
        if (!ev.target || typeof ev.target.closest !== 'function') return;
        if (!ev.target.closest('.dec-snooze-wrap')) {
          document.querySelectorAll('.dec-snooze-menu').forEach(m => { m.hidden = true; });
          document.querySelectorAll('[data-dec-snooze-btn]').forEach(b => b.setAttribute('aria-expanded', 'false'));
        }
      });
    }

    // 2. Pick snooze duration (saved in localStorage pt.inbox.snoozed)
    el.querySelectorAll('[data-dec-snooze-pick]').forEach(btn => btn.addEventListener('click', e => {
      e.preventDefault();
      e.stopPropagation();
      const key = btn.dataset.decSnoozeKey || '';
      const preset = btn.dataset.decSnoozePick || '1h';
      const label = preset === 'tomorrow' ? '내일 아침' : (preset === 'next_week' ? '다음 주' : '1시간 뒤');
      if (!key) return;
      const map = loadInboxSnoozedLocal();
      const prevExp = map[key];
      map[key] = computeInboxSnoozeExpiry(preset);
      saveInboxSnoozedLocal(map);
      closeAllSnoozeMenus();
      toast(`${label}에 다시 알려 드릴게요.`, 'ok', {
        label: '되돌리기',
        onClick: () => {
          const cur = loadInboxSnoozedLocal();
          if (prevExp) cur[key] = prevExp;
          else delete cur[key];
          saveInboxSnoozedLocal(cur);
          toast('미루기를 취소했어요.', 'info');
          if (state.tab === 'threads') renderThreadsView(document.getElementById('mainView'));
        },
      });
      renderThreadsView(el);
    }));

    // 3. Unsnooze item
    el.querySelectorAll('[data-dec-unsnooze]').forEach(btn => btn.addEventListener('click', e => {
      e.preventDefault();
      e.stopPropagation();
      const key = btn.dataset.decUnsnooze || '';
      if (!key) return;
      const map = loadInboxSnoozedLocal();
      if (Object.prototype.hasOwnProperty.call(map, key)) {
        delete map[key];
        saveInboxSnoozedLocal(map);
      }
      toast('다시 확인할 일에 올렸어요.', 'ok');
      renderThreadsView(el);
    }));

    // 4. Empty state toggle for viewing snoozed items
    el.querySelector('#btnToggleSnoozedInbox')?.addEventListener('click', () => {
      state._showSnoozedInbox = !state._showSnoozedInbox;
      renderThreadsView(el);
    });

    // 5. Inline short choice buttons for reversible decisions ([8-04] + [8-07])
    el.querySelectorAll('[data-dec-inline-opt]').forEach(btn => btn.addEventListener('click', async e => {
      e.preventDefault();
      e.stopPropagation();
      const threadId = btn.dataset.decThreadId || '';
      const optId = btn.dataset.decInlineOpt || '';
      const optLabel = btn.dataset.decOptLabel || optId;
      if (!threadId || !optId) return;
      const group = btn.closest('.dec-inline-choices');
      const groupBtns = group ? Array.from(group.querySelectorAll('button')) : [btn];
      groupBtns.forEach(b => { b.disabled = true; });
      const origTxt = btn.textContent;
      btn.textContent = '확정 중…';
      try {
        await resolveThreadWithFeedback(threadId, {
          selected_option_id: optId,
          selected_option_label: optLabel,
          resolution: `[선택 확정] ${optLabel}`,
          decided_by: 'human',
        }, optLabel);
        await ensureThreadDetail(threadId, true);
        await refreshAll();
      } catch (err) {
        toast((err && err.message) || '결정 확정에 실패했어요.', 'err');
        groupBtns.forEach(b => { b.disabled = false; });
        btn.textContent = origTxt;
      }
    }));

    // 6. Custom-handled actions with upgraded [8-07] toasts (no double-firing bindUnifiedInboxActions)
    el.querySelectorAll('[data-dec-act]').forEach(btn => btn.addEventListener('click', async e => {
      e.preventDefault();
      e.stopPropagation();
      if (btn.disabled) return;
      const act = btn.dataset.decAct;
      const targetType = btn.dataset.hmTargetType || '';
      const targetId = btn.dataset.hmTargetId || '';
      const inboxKind = btn.dataset.hmInboxKind || '';
      const itemEl = btn.closest('.hm-inbox-item');
      const errEl = itemEl ? itemEl.querySelector('.hm-row-err') : null;
      if (errEl) { errEl.textContent = ''; errEl.hidden = true; }
      const idemKey = btn.dataset.idemKey || (btn.dataset.idemKey = makeIdempotencyKey());
      btn.disabled = true;
      btn.setAttribute('aria-busy', 'true');
      try {
        if (act === 'approve') {
          if (targetType === 'area' || inboxKind === 'area_approval') {
            await api(`/api/areas/${encodeURIComponent(targetId)}/approve`, {
              method: 'POST',
              headers: idempotencyHeaders(idemKey),
              body: JSON.stringify({ approved_by: 'human' }),
            });
            clearRejectedAreaLocal(targetId);
            const areaObj = (state.areas || []).find(a => a && a.area_id === targetId);
            const unassigned = (state.tasks || []).filter(t => t && t.area_id === targetId && !t.assignee_id && !t.assignee_person_id && t.status !== 'done' && t.status !== 'cancelled');
            if (unassigned.length > 0) {
              toast(`승인했어요 · 할일 담당자가 아직 없어요 (${unassigned.length}건)`, 'ok', {
                label: '맡기기',
                onClick: async () => { await openTaskInspector(unassigned[0], { fromTab: 'threads', keepTab: true }); },
              });
            } else {
              toast(`승인했어요 · '${(areaObj && areaObj.name) || '새 영역'}'에서 작업을 이어갈 수 있어요`, 'ok');
            }
          } else {
            await api(`/api/tasks/${encodeURIComponent(targetId)}/approve-proposal`, {
              method: 'POST',
              headers: idempotencyHeaders(idemKey),
              body: JSON.stringify({}),
            });
            const tk = (state.tasks || []).find(t => t && t.task_id === targetId);
            const needsOwner = tk && !tk.assignee_id && !tk.assignee_person_id;
            if (needsOwner) {
              toast('제안을 받았어요 · 할일 담당자가 아직 없어요', 'ok', {
                label: '맡기기',
                onClick: async () => { await openTaskInspector(tk, { fromTab: 'threads', keepTab: true }); },
              });
            } else {
              toast(`제안을 받았어요 · '${truncText((tk && tk.title) || '할일', 20)}' 목록에 올렸어요`, 'ok');
            }
          }
          delete btn.dataset.idemKey;
          await refreshAll();
        } else if (act === 'close') {
          const tk = (state.tasks || []).find(t => t && t.task_id === targetId);
          const r = await api(`/api/tasks/${encodeURIComponent(targetId)}/transition`, {
            method: 'POST',
            headers: idempotencyHeaders(idemKey),
            body: JSON.stringify({ status: 'done', actor: 'human' }),
          });
          delete btn.dataset.idemKey;
          toast(`마감했어요 · '${truncText((tk && tk.title) || '할일', 20)}' 완료로 옮겼어요`, 'ok', undoToastAction(r?._undoEntryId));
          await refreshAll();
        } else if (act === 'approve_member_done') {
          await api(`/api/tasks/${encodeURIComponent(targetId)}/member-check/approve`, {
            method: 'POST',
            headers: idempotencyHeaders(idemKey),
            body: JSON.stringify({}),
          });
          delete btn.dataset.idemKey;
          const tk = (state.tasks || []).find(t => t && t.task_id === targetId);
          toast(`확인했어요 · '${truncText((tk && tk.title) || '할일', 20)}' 완료로 옮겼어요`, 'ok', {
            label: '되돌리기',
            onClick: async () => {
              try {
                await api(`/api/tasks/${encodeURIComponent(targetId)}/transition`, {
                  method: 'POST',
                  body: JSON.stringify({ status: 'verifying', actor: 'human' }),
                });
                toast('완료 처리를 되돌렸어요.', 'info');
                await refreshAll();
              } catch (e2) { toast((e2 && e2.message) || '되돌리지 못했어요.', 'err'); }
            },
          });
          await refreshAll();
        }
      } catch (err) {
        const msg = (err && err.message) ? err.message : '처리에 실패했어요.';
        if (errEl) { errEl.textContent = msg; errEl.hidden = false; }
        toast(msg, 'err');
      } finally {
        if (btn.isConnected) {
          btn.disabled = false;
          btn.removeAttribute('aria-busy');
        }
      }
    }));
  }

  async function openRefKeepTab(ref, opts = {}) {
    const rawKind = ref && ref.kind;
    const kind = (typeof normalizeRefKind === 'function')
      ? normalizeRefKind(rawKind)
      : String(rawKind || '').trim().toLowerCase();
    const id = ref && ref.id !== undefined && ref.id !== null ? String(ref.id).trim() : '';
    if (!kind || !id) return false;
    const sourceTab = opts.sourceTab || state.tab;
    state._inspOpenedFromTab = sourceTab;
    const inspOpts = { fromTab: sourceTab, keepTab: true };
    if (kind === 'task') {
      const findTask = () => (state.tasks || []).find(t => t && t.task_id === id)
        || ((state.wbs?.milestones || []).flatMap(m => m.tasks || []).find(t => t && t.task_id === id))
        || ((state.wbs?.unscheduled_tasks || []).find(t => t && t.task_id === id));
      let tk = findTask();
      if (!tk) {
        try {
          const fetched = await api(`/api/tasks/${encodeURIComponent(id)}`);
          tk = (fetched && fetched.task) || (fetched && fetched.task_id ? fetched : null);
        } catch {}
      }
      if (tk) {
        await openTaskInspector(tk, inspOpts);
        return true;
      }
      toast('해당 할일을 찾을 수 없어요.', 'err');
      return false;
    }
    if (kind === 'area') {
      const area = (state.areas || []).find(a => a && (a.area_id === id || a.name === id));
      if (area) {
        openAreaInspector(area, inspOpts);
        return true;
      }
      toast('해당 영역을 찾을 수 없어요.', 'err');
      return false;
    }
    if (kind === 'pr' || kind === 'inflight') {
      const cleanPrNum = id.replace(/^#/, '');
      const cleanInfId = id.replace(/^INF:/i, '');
      const items = ((state.inflight && state.inflight.sections) || []).flatMap(s => s.items || []);
      const item = items.find(it => it && (
        String(it.pr_number || '') === cleanPrNum
        || String(it.id || '') === id
        || String(it.id || '') === cleanInfId
      ));
      if (item) {
        await openInflightInspector(item, inspOpts);
        return true;
      }
      const tk = (state.tasks || []).find(t => t && (t.task_id === id || t.task_id === cleanInfId));
      if (tk) {
        await openTaskInspector(tk, inspOpts);
        return true;
      }
      toast('해당 PR을 찾을 수 없어요.', 'err');
      return false;
    }
    if (kind === 'thread' || kind === 'decision') {
      state.activeThreadId = id;
      await ensureThreadDetail(id, true);
      await openThreadInspector(id, inspOpts);
      return true;
    }
    if (kind === 'milestone') {
      const ms = ((state.wbs?.milestones || []).concat(state.overview?.milestones || [], state.milestones || []))
        .find(m => m && m.milestone_id === id);
      if (ms) {
        openMilestoneInspector(ms, inspOpts);
        return true;
      }
      toast('해당 목표를 찾을 수 없어요.', 'err');
      return false;
    }
    if (kind === 'device') {
      const dev = (state.devices || []).find(d => d && (d.host_id === id || d.display_name === id));
      if (dev) {
        openDeviceInspector(dev, inspOpts);
        return true;
      }
      toast('해당 컴퓨터를 찾을 수 없어요.', 'err');
      return false;
    }
    if (kind === 'person') {
      if (typeof openPersonInspector === 'function') {
        const person = (state.people || []).find(p => p && (p.person_id === id || p.id === id || p.display_name === id))
          || (id === 'owner' ? { person_id: 'owner', display_name: '대표', role: 'owner' } : null);
        if (person) {
          openPersonInspector(person);
          return true;
        }
      }
    }
    return false;
  }

  function ensureDecUxGlobalBindings() {
    if (typeof document === 'undefined' || window._ptDecUxBound) return;
    window._ptDecUxBound = true;
    document.addEventListener('click', async e => {
      const t = e.target;
      if (!t || typeof t.closest !== 'function') return;

      // 1. [8-02] 제안/새 영역 "안 할래요" 인라인 사유 슬롯 (Home · Decisions 인박스 공용)
      const rejBtn = t.closest('[data-hm-act="reject_proposal"]');
      if (rejBtn) {
        e.preventDefault();
        e.stopPropagation();
        const itemEl = rejBtn.closest('.hm-inbox-item');
        const slotEl = itemEl ? itemEl.querySelector('.hm-inline-slot') : null;
        const errEl = itemEl ? itemEl.querySelector('.hm-row-err') : null;
        const targetType = rejBtn.dataset.hmTargetType || '';
        const targetId = rejBtn.dataset.hmTargetId || '';
        const inboxKind = rejBtn.dataset.hmInboxKind || '';
        const isArea = targetType === 'area' || inboxKind === 'area_approval';
        if (!targetId) return;
        const rootList = rejBtn.closest('.hm-inbox-list') || document;
        const closeSlot = s => {
          if (!s) return;
          s.hidden = true;
          s.innerHTML = '';
          if (s.dataset) delete s.dataset.mode;
        };
        if (!slotEl) {
          try {
            if (isArea) await rejectAreaProposal(targetId, '');
            else await rejectTaskProposal(targetId, '');
          } catch (err) { toast(err.message || '처리에 실패했어요.', 'err'); }
          return;
        }
        const wasOpen = !slotEl.hidden && slotEl.dataset.mode === 'reject_proposal';
        rootList.querySelectorAll('.hm-inline-slot').forEach(closeSlot);
        if (wasOpen) {
          if (typeof flushPendingSseRefresh === 'function') flushPendingSseRefresh();
          return;
        }
        slotEl.dataset.mode = 'reject_proposal';
        slotEl.dataset.lastTouchedAt = String(Date.now());
        slotEl.hidden = false;
        slotEl.innerHTML = `
          <div class="hm-inline-panel" role="form" aria-label="안 할래요 이유 입력">
            <input type="text" class="hm-inline-inp" placeholder="안 할래요 이유를 적어 주세요 (선택)" maxlength="300" aria-label="안 할래요 이유 (선택)">
            <div class="hm-inline-acts">
              <button type="button" class="btn sm danger" data-hm-reject-confirm="1">안 할래요</button>
              <button type="button" class="btn sm ghost" data-hm-inline-cancel="1">취소</button>
            </div>
          </div>`;
        const inp = slotEl.querySelector('.hm-inline-inp');
        const confirmBtn = slotEl.querySelector('[data-hm-reject-confirm]');
        const cancelBtn = slotEl.querySelector('[data-hm-inline-cancel]');
        let busy = false;
        const doReject = async () => {
          if (busy) return;
          busy = true;
          if (errEl) { errEl.textContent = ''; errEl.hidden = true; }
          if (confirmBtn) { confirmBtn.disabled = true; confirmBtn.textContent = '처리하는 중…'; }
          const reason = String((inp && inp.value) || '').trim();
          try {
            if (isArea) await rejectAreaProposal(targetId, reason);
            else await rejectTaskProposal(targetId, reason);
            closeSlot(slotEl);
          } catch (err) {
            const msg = (err && err.message) ? err.message : '처리에 실패했어요.';
            if (errEl) { errEl.textContent = msg; errEl.hidden = false; }
            toast(msg, 'err');
            if (confirmBtn && confirmBtn.isConnected) { confirmBtn.disabled = false; confirmBtn.textContent = '안 할래요'; }
          } finally {
            busy = false;
            if (typeof flushPendingSseRefresh === 'function') flushPendingSseRefresh();
          }
        };
        confirmBtn?.addEventListener('click', ev => { ev.stopPropagation(); doReject(); });
        cancelBtn?.addEventListener('click', ev => {
          ev.stopPropagation();
          closeSlot(slotEl);
          if (typeof flushPendingSseRefresh === 'function') flushPendingSseRefresh();
        });
        inp?.addEventListener('input', () => { slotEl.dataset.lastTouchedAt = String(Date.now()); });
        inp?.addEventListener('keydown', ev => {
          const ime = (typeof isImeComposing === 'function') ? isImeComposing(ev) : Boolean(ev && (ev.isComposing || ev.keyCode === 229 || ev.which === 229));
          if (ime) return;
          if (ev.key === 'Enter') { ev.preventDefault(); doReject(); }
          else if (ev.key === 'Escape') {
            ev.preventDefault();
            closeSlot(slotEl);
            if (typeof flushPendingSseRefresh === 'function') flushPendingSseRefresh();
          }
        });
        inp?.focus();
        return;
      }

      // 2. [8-03] 어디서 막힘을 풀든 공유 답하고 풀기 모달 사용
      const unbBtn = t.closest('[data-hm-act="unblock"]');
      if (unbBtn && typeof openUnblockModal === 'function') {
        const targetId = unbBtn.dataset.hmTargetId || '';
        if (!targetId) return;
        e.preventDefault();
        e.stopPropagation();
        const tk = (state.tasks || []).find(x => x && x.task_id === targetId) || { task_id: targetId };
        openUnblockModal(tk);
        return;
      }

      // 3. [8-02] decisionCardInboxActionsHtml의 받기 / 안 할래요 버튼
      const propAppBtn = t.closest('[data-proposal-approve]');
      if (propAppBtn) {
        const pid = propAppBtn.dataset.proposalApprove || '';
        if (!pid) return;
        e.preventDefault();
        e.stopPropagation();
        propAppBtn.disabled = true;
        try {
          await api(`/api/tasks/${encodeURIComponent(pid)}/approve-proposal`, { method: 'POST', body: JSON.stringify({}) });
          toast('제안을 받았어요.', 'ok');
          await refreshAll();
        } catch (err) {
          toast((err && err.message) || '제안을 받지 못했어요.', 'err');
          propAppBtn.disabled = false;
        }
        return;
      }
      const propRejBtn = t.closest('[data-proposal-reject]');
      if (propRejBtn) {
        const pid = propRejBtn.dataset.proposalReject || '';
        if (!pid) return;
        e.preventDefault();
        e.stopPropagation();
        propRejBtn.disabled = true;
        try {
          await rejectTaskProposal(pid, '');
        } catch (err) {
          toast((err && err.message) || '처리에 실패했어요.', 'err');
          propRejBtn.disabled = false;
        }
        return;
      }

      // 4. [8-06] 홈/결정 확인할 일 목록 제목·이유 클릭 → 탭 전환 없이 우측 인스펙터만 열기
      const refEl = t.closest('.hm-inbox-list [data-ref]');
      if (refEl) {
        if (refEl.getAttribute('aria-disabled') === 'true' || refEl.dataset.noref === 'zero' || refEl.disabled) return;
        const raw = String(refEl.getAttribute('data-ref') || '').trim();
        const colonIdx = raw.indexOf(':');
        if (colonIdx <= 0) return;
        const kind = raw.slice(0, colonIdx).trim();
        const id = raw.slice(colonIdx + 1).trim();
        if (!kind || !id) return;
        if (state.tab === 'portfolio' || state.tab === 'threads') {
          e.preventDefault();
          e.stopPropagation();
          await openRefKeepTab({ kind, id }, { sourceTab: state.tab });
        }
      }
    }, true);
  }
  if (typeof window !== 'undefined') {
    window.loadRejectedAreasLocal = loadRejectedAreasLocal;
    window.saveRejectedAreaLocal = saveRejectedAreaLocal;
    window.clearRejectedAreaLocal = clearRejectedAreaLocal;
    window.rejectAreaProposal = rejectAreaProposal;
    window.restoreAreaProposal = restoreAreaProposal;
    window.rejectTaskProposal = rejectTaskProposal;
    window.openRefKeepTab = openRefKeepTab;
    ensureDecUxGlobalBindings();
  }

  function decisionCardInboxActionsHtml(it) {
    if (it.kind === 'task_proposal') {
      return `<div class="thr-card-acts">
        <button type="button" class="btn xs primary" data-proposal-approve="${esc(it.refId)}" title="제안된 할일을 받아 프로젝트에 반영합니다">받기</button>
        <button type="button" class="btn xs" data-proposal-reject="${esc(it.refId)}" title="이 제안을 받지 않기로 합니다">안 할래요</button>
      </div>`;
    }
    if (it.kind === 'member_check') {
      const rawIt = it.raw || {};
      const rawMeta = (rawIt.meta && typeof rawIt.meta === 'object') ? rawIt.meta : {};
      const rawSub = String(rawIt.subtitle || it.reason || '');
      const isMeDone = rawMeta.me_done === true || /다\s*했대요/.test(rawSub);
      if (isMeDone) {
        const mcTid = String(it.targetId || it.refId || rawMeta.task_id || '').trim();
        const lbl = String(it.title || '팀원이 다 했대요').trim();
        return `<div class="thr-card-acts">
          <button type="button" class="btn xs primary" data-hm-act="approve_member_done" data-hm-target-type="task" data-hm-target-id="${esc(mcTid)}" data-hm-inbox-kind="member_check" aria-label="${esc(`${lbl} 확인했어요`)}">확인했어요</button>
          <button type="button" class="btn xs" data-hm-act="return_member_done" data-hm-target-type="task" data-hm-target-id="${esc(mcTid)}" data-hm-inbox-kind="member_check" aria-label="${esc(`${lbl} 돌려보내기`)}">돌려보내기</button>
        </div>
        <div class="hm-inline-slot" hidden></div>
        <div class="hm-row-err" role="alert" hidden></div>`;
      }
      return `<div class="thr-card-hint" role="note">${icoSvg('shield', 11)} 주인 컴퓨터의 검증·확인이 필요합니다 — 카드를 누르면 과제 상세가 열립니다.</div>`;
    }
    if (it.kind === 'link_unconfirmed') {
      return `${renderLinkUnconfirmedMetaHtml(it.raw)}${renderLinkUnconfirmedActionsHtml(it.raw, it.title)}`;
    }
    if (it.kind === 'link_conflict') {
      return renderLinkConflictMetaHtml(it.raw);
    }
    return '';
  }

  function buildDecisionItems() {
    if (typeof buildCurrentHomeModel === 'function') {
      const hm = buildCurrentHomeModel(Date.now());
      return Array.isArray(hm && hm.inboxItems) ? hm.inboxItems : [];
    }
    return [];
  }

  function getReactions(msgKey) {
    if (!state.reactions[msgKey]) {
      state.reactions[msgKey] = {
        agree: 0,
        review: 0,
        risk: 0,
        mine: new Set()
      };
    }
    return state.reactions[msgKey];
  }

  function buildWorkReceiptSteps(author, thread, linkedTask, audits) {
    const low = String(author || '').toLowerCase();
    if (low === 'human' || low === '대표' || low === 'pm') return null;
    if (!Array.isArray(audits) || !audits.length) return null;
    const steps = audits.slice(0, 4).map(a => ({
      label: `${a.event || 'step'} · ${a.actor || author}`,
      ms: a.at
    }));
    const firstMs = Number(steps[0]?.ms || 0);
    const lastMs = Number(steps[steps.length - 1]?.ms || 0);
    const secs = firstMs > 0 && lastMs >= firstMs ? Math.round((lastMs - firstMs) / 1000) : 0;
    return { count: steps.length, secs, steps };
  }

  function findInlineApprovalGate(thread, linkedTask, linkedArea) {
    if (!thread) return null;
    const waitingOn = String(thread.waiting_on || '').toLowerCase() || (thread.status === 'needs_human' ? 'human' : 'none');
    const unresolved = thread.status !== 'resolved' && thread.status !== 'deferred';
    // 1) 외부/에이전트 대기는 즉시 결단이 아니라 차분한 대기 카드로 표시
    if (unresolved && (waitingOn === 'external' || waitingOn === 'agent')) {
      const areas = [...new Set([thread.area_name || thread.area_id, ...parseList(thread.related_areas)].filter(Boolean))];
      const waitLabel = waitingOn === 'external' ? '외부 응답·승인' : '에이전트 작업';
      return {
        kind: 'thread_resolve',
        targetId: thread.thread_id,
        headline: `[${thread.title}] 안건은 현재 ${waitLabel} 대기 중입니다`,
        code: `thread: ${thread.thread_id} · waiting_on: ${waitingOn}\nwaiting_reason: ${thread.waiting_reason || '-'} · impact_areas: ${areas.join(' ↔ ') || 'shared'}`,
        approveLabel: '해결 완료 처리',
        waitingOn
      };
    }
    // 2) 연결된 미승인 영역
    if (linkedArea && !linkedArea.approved_by) {
      return {
        kind: 'area_approval',
        targetId: linkedArea.area_id,
        headline: `${linkedArea.owner_host || '에이전트'}가 ${linkedArea.name} 영역 경계 승인을 기다리고 있습니다`,
        code: `area: ${linkedArea.name} (${linkedArea.branch || '-'})\nscope_globs: ${parseList(linkedArea.scope_globs).join(', ') || '*'}`,
        approveLabel: '승인하기',
        waitingOn
      };
    }
    // 3) 연결된 차단/머지 대기 과제 또는 inbox 항목 (TEAM-03: 제안 승인 · 팀원 검증 관문 추가)
    const relInbox = (state.inbox || []).find(ib =>
      (thread.task_id && ib.ref_id === thread.task_id) ||
      (thread.area_id && ib.area_id === thread.area_id && ib.kind !== 'thread')
    );
    if (relInbox && ['merge_pr', 'blocked_task', 'task_proposal', 'member_check'].includes(relInbox.kind)) {
      if (relInbox.kind === 'task_proposal') {
        return {
          kind: 'task_proposal',
          targetId: relInbox.ref_id,
          headline: `${relInbox.meta?.proposer_name || '초대된 팀원'}님이 [${relInbox.meta?.task_title || thread.title}] 할일을 제안했어요`,
          code: `task: ${relInbox.ref_id} · proposed_by: ${relInbox.meta?.proposed_by_person_id || '-'}\n받으면 제안된 할일이 프로젝트에 반영됩니다`,
          approveLabel: '받기',
          waitingOn
        };
      }
      if (relInbox.kind === 'member_check') {
        const mcSub = String(relInbox.subtitle || '');
        const isMeDone = relInbox.meta?.me_done === true || /다\s*했대요/.test(mcSub);
        if (isMeDone) {
          const mcName = String(relInbox.meta?.member_name || '').trim() || (() => {
            const m = mcSub.match(/([^\s·|]+)님이\s*다\s*했대요/);
            return (m && m[1]) ? m[1] : '팀원';
          })();
          return {
            kind: 'member_check',
            targetId: relInbox.ref_id,
            headline: `${mcName}님이 다 했대요 — 확인해 주세요`,
            code: '',
            approveLabel: '확인했어요',
            isMeDone: true,
            waitingOn
          };
        }
        return {
          kind: 'member_check',
          targetId: relInbox.ref_id,
          headline: `[${relInbox.meta?.task_title || thread.title}] 초대된 팀원 작업의 검증 확인이 필요합니다`,
          code: `task: ${relInbox.ref_id} · 상태: verifying\n팀원 장치가 제출한 증거(evidence)를 주인 컴퓨터에서 확인해야 합니다`,
          approveLabel: '확인 · 과제 상세 열기',
          isMeDone: false,
          waitingOn
        };
      }
      const prTxt = linkedTask?.pr_number ? `PR #${linkedTask.pr_number}` : relInbox.ref_id;
      const danger = linkedTask?.merge_danger_door || (relInbox.severity === 'critical' ? 'one-way' : 'two-way');
      const dangerLbl = String(danger).replace(/one-way/gi, '승인 필수').replace(/two-way/gi, '자동 가능');
      return {
        kind: relInbox.kind,
        targetId: relInbox.ref_id,
        headline: `${linkedTask?.assignee_id || 'mac-verifier'}가 ${prTxt} (${dangerLbl}) 진행 승인을 요청했습니다`,
        code: `task: ${relInbox.ref_id} · merge_danger: ${danger}\nblast_radius: ${(relInbox.meta?.affected_areas || [thread.area_name || 'core']).join(', ')}`,
        approveLabel: relInbox.kind !== 'merge_pr' ? '승인 · 차단 해제'
          : relInbox.meta?.pr_number ? '승인 · 병합 진행' : '확인 · 완료로 표시',
        waitingOn
      };
    }
    // 4) one-way / needs_human / blocker 미해결 스레드
    if (unresolved &&
        (thread.status === 'needs_human' || thread.severity === 'critical' || thread.kind === 'blocker')) {
      const areas = [...new Set([thread.area_name || thread.area_id, ...parseList(thread.related_areas)].filter(Boolean))];
      return {
        kind: 'thread_resolve',
        targetId: thread.thread_id,
        headline: `${thread.created_by || '에이전트'}가 [${thread.title}] 안건에 대한 결정을 기다리고 있습니다`,
        code: '',
        approveLabel: '승인 · 결정 확정',
        waitingOn
      };
    }
    return null;
  }

  function loadThreadTriagePrefs() {
    let pinned = [], snoozed = {}, read = {};
    try { pinned = JSON.parse(localStorage.getItem('pt.threads.pinned') || '[]'); } catch {}
    try { snoozed = JSON.parse(localStorage.getItem('pt.threads.snoozed') || '{}'); } catch {}
    try { read = JSON.parse(localStorage.getItem('pt.threads.read') || '{}'); } catch {}
    const now = Date.now();
    Object.keys(snoozed).forEach(k => { if (Number(snoozed[k]) <= now) delete snoozed[k]; });
    return { pinned: new Set(Array.isArray(pinned) ? pinned : []), snoozed, read };
  }
  function saveThreadPin(threadId) {
    const p = loadThreadTriagePrefs();
    if (p.pinned.has(threadId)) p.pinned.delete(threadId); else p.pinned.add(threadId);
    try { localStorage.setItem('pt.threads.pinned', JSON.stringify(Array.from(p.pinned))); } catch {}
    return p.pinned.has(threadId);
  }
  function saveThreadSnooze(threadId, hours = 1) {
    const p = loadThreadTriagePrefs();
    if (p.snoozed[threadId] && hours === 0) delete p.snoozed[threadId];
    else p.snoozed[threadId] = Date.now() + hours * 3600000;
    try { localStorage.setItem('pt.threads.snoozed', JSON.stringify(p.snoozed)); } catch {}
  }
  function markThreadRead(threadId) {
    if (!threadId) return;
    const p = loadThreadTriagePrefs();
    p.read[threadId] = Date.now();
    try { localStorage.setItem('pt.threads.read', JSON.stringify(p.read)); } catch {}
  }
  // BB-07: ::task{id="..."} → 인라인 과제 상태 카드 HTML (esc로 모든 필드 이스케이프, 과제 캐시 미스 시 컴팩트 필)
  function renderInlineTaskCardHtml(taskId) {
    const id = String(taskId || '').trim();
    const t = (state.tasks || []).find(x => x.task_id === id);
    if (!t) {
      return `<button type="button" class="inline-task-card is-orphan" data-md-task="${esc(id)}" title="할일 상세 열기"><span class="itc-status" aria-hidden="true">할일</span><span class="itc-title">할일 상세 보기</span></button>`;
    }
    const st = String(t.status || 'planned');
    const ST_LBL = {
      planned: '예정', queued: '대기', assigned: '할당', running: '실행중', in_progress: '진행중',
      verifying: '검증중', verified: '검증됨', review: '리뷰중', done: '완료', blocked: '차단',
      failed: '실패', at_risk: '위험', cancelled: '취소', paused: '일시중지', active: '진행중'
    };
    const stLbl = ST_LBL[st] || st;
    const rawAssignee = t.assignee_id && !/^mcp-/i.test(t.assignee_id) ? resolvePeerDisplayName(t.assignee_id, t) : '';
    const cleanAssignee = rawAssignee && !/^mcp-/i.test(rawAssignee) ? rawAssignee : '';
    return `<button type="button" class="inline-task-card" data-md-task="${esc(id)}" title="${esc(truncText(t.title || '할일', 90))} — 할일 상세 열기"><span class="itc-status s-${esc(st)}">${esc(stLbl)}</span><span class="itc-title">${esc(truncText(t.title || '할일', 48))}</span>${cleanAssignee ? `<span class="itc-assignee">@${esc(truncText(cleanAssignee, 16))}</span>` : ''}</button>`;
  }

  function renderMarkdownLite(rawText) {
    const raw = String(rawText || '');
    const blocks = [];
    // BB-07: ::task{id="T-XXXXXX"} / ::task{id=T-XXXXXX} 지시자를 esc() 이전에 플레이스홀더로 치환한다.
    // (1) esc()가 "를 &quot;로 바꿔 매칭이 깨지는 것 방지, (2) 이후 T-[A-Z0-9]{6,} 칩 정규식이
    // 렌더된 .inline-task-card HTML을 이중 치환해 파손하는 것 방지. 모든 삽입 필드는 esc() 처리.
    const taskCards = [];
    const withPlaceholders = raw.replace(/```([a-zA-Z0-9_-]*)\n?([\s\S]*?)```/g, (_, lang, code) => {
      const idx = blocks.length;
      const trimmed = String(code || '').replace(/\n$/, '');
      blocks.push(`<div class="mob-code-wrap"><pre><code>${esc(trimmed)}</code></pre><button type="button" class="mob-code-copy-btn" data-mob-copy-code="${esc(trimmed)}" aria-label="코드 블록 복사">복사</button></div>`);
      return `\u0000CODEBLOCK_${idx}\u0000`;
    }).replace(/::task\{\s*id\s*=\s*"?(T-[A-Z0-9]{6,})"?\s*\}/g, (_, id) => {
      const idx = taskCards.length;
      taskCards.push(renderInlineTaskCardHtml(id));
      return `\u0000TASKCARD_${idx}\u0000`;
    });
    let html = esc(withPlaceholders)
      .replace(/`([^`\n]+)`/g, '<code class="md-code">$1</code>')
      .replace(/\*\*([^*\n]+)\*\*/g, '<b>$1</b>')
      .replace(/(^|\n)- ([^\n]+)/g, '$1• $2')
      .replace(/\b(T-[A-Z0-9]{2,})\b/g, (_, id) => {
        const tObj = (state.tasks || []).find(t => t && t.task_id === id);
        const lbl = tObj && tObj.title ? `할일 · ${truncText(tObj.title, 20)}` : '관련 할일';
        return `<button type="button" class="md-ref-chip" data-md-task="${esc(id)}" title="할일 상세 열기">${esc(lbl)}</button>`;
      })
      .replace(/(@[a-zA-Z0-9_가-힣.-]+)/g, '<span class="mention-tok">$1</span>')
      .replace(/\n/g, '<br>');
    blocks.forEach((b, idx) => {
      html = html.replace(`\u0000CODEBLOCK_${idx}\u0000`, b);
    });
    taskCards.forEach((b, idx) => {
      html = html.replace(`\u0000TASKCARD_${idx}\u0000`, b);
    });
    return html;
  }

  // =========================================================
  // BB-07: 구조화 질문 카드 (thread_interactions) 렌더 헬퍼
  // detail.interactions || [] — 서버(BB-05) 없는 구버전에서는 빈 []로 우아하게 무동작.
  // POST /api/interactions/{id}/answer · /dismiss는 오직 사용자 명시적 클릭 시에만 호출.
  // =========================================================
  function qcardBadgeLabel(kind, status) {
    const isGate = String(kind || '') === 'approval_gate';
    if (status === 'answered') return isGate ? '승인 게이트 · 응답 완료' : '질문 카드 · 응답 완료';
    if (status === 'dismissed') return isGate ? '승인 게이트 · 무시됨' : '질문 카드 · 무시됨';
    return isGate ? '승인 게이트 · 응답 대기' : '질문 카드 · 응답 대기';
  }

  function qcardExpiryLabel(inter) {
    const exp = Number(inter && (inter.expires_at || inter.expire_at) || 0);
    if (!exp) return '';
    const diff = exp - Date.now();
    if (diff <= 0) return '⏱ 만료됨';
    if (diff < 3600000) return `⏱ ${Math.max(1, Math.ceil(diff / 60000))}분 남음`;
    if (diff < 86400000) return `⏱ ${Math.ceil(diff / 3600000)}시간 남음`;
    return `⏱ ${Math.ceil(diff / 86400000)}일 남음`;
  }

  function qcardSelKey(interactionId, qIdx) {
    return `${interactionId}::${qIdx}`;
  }

  function qcardQuestionHtml(inter, q, qi) {
    const multi = Boolean(q && q.multi_select);
    const opts = (Array.isArray(q && q.options) ? q.options : []).filter(o => o && (o.label || o.description));
    const allowFree = q ? q.allow_free_text !== false : false;
    const sel = (state.qcardSel[qcardSelKey(inter.interaction_id, qi)] || { opts: new Set(), free: '' });
    const role = multi ? 'checkbox' : 'radio';
    const groupRole = multi ? 'group' : 'radiogroup';
    const prompt = String((q && q.prompt) || '');
    const ariaLbl = `질문 ${qi + 1}: ${String((q && q.header) || '')} ${prompt}`.trim();
    const optHtml = opts.map((opt, oi) => {
      const on = sel.opts.has(oi);
      const label = String(opt.label || '');
      const desc = opt.description ? String(opt.description) : '';
      const preview = opt.preview ? String(opt.preview) : '';
      const optVal = String((opt && opt.value !== undefined && opt.value !== null && opt.value !== '') ? opt.value : label);
      return `
        <div class="qcard-opt-wrap">
          <button type="button" class="qcard-opt ${on ? 'on' : ''}" role="${role}" aria-checked="${on ? 'true' : 'false'}" data-q-inter="${esc(inter.interaction_id)}" data-q-idx="${qi}" data-q-opt="${oi}" data-q-val="${esc(optVal)}" aria-label="${esc(label)}">
            <span class="qcard-opt-radio" aria-hidden="true"></span>
            <span class="qcard-opt-body">
              <span class="qcard-opt-label">${esc(label)}</span>
              ${desc ? `<span class="qcard-opt-desc">${esc(desc)}</span>` : ''}
            </span>
          </button>
          ${preview ? `<details class="qcard-preview"><summary>미리보기 보기</summary><pre><code>${esc(preview)}</code></pre></details>` : ''}
        </div>`;
    }).join('');
    const freeOn = allowFree && (sel.opts.has('free') || String(sel.free || '').trim() !== '');
    return `
      <div class="qcard-q" data-qcard-q="${qi}">
        <div class="qcard-q-hdr">
          <span class="qcard-chip">Q${qi + 1}</span>
          ${q && q.header ? `<span class="qcard-q-header">${esc(String(q.header))}</span>` : ''}
          <span class="qcard-multi">${multi ? '복수 선택 가능' : '단일 선택'}</span>
        </div>
        ${prompt ? `<div class="qcard-prompt">${esc(prompt)}</div>` : ''}
        <div class="qcard-opts" role="${groupRole}" aria-label="${esc(ariaLbl)}">
          ${optHtml}
          ${allowFree ? `
            <div class="qcard-free">
              <button type="button" class="qcard-opt qcard-opt-free ${freeOn ? 'on' : ''}" role="${role}" aria-checked="${freeOn ? 'true' : 'false'}" data-q-inter="${esc(inter.interaction_id)}" data-q-idx="${qi}" data-q-opt="free" aria-label="기타 (직접 입력)">
                <span class="qcard-opt-radio" aria-hidden="true"></span>
                <span class="qcard-opt-body"><span class="qcard-opt-label">기타 (직접 입력)</span></span>
              </button>
              <input type="text" class="qcard-free-input" data-q-inter="${esc(inter.interaction_id)}" data-q-idx="${qi}" value="${esc(String(sel.free || ''))}" placeholder="직접 입력 내용을 적어주세요" aria-label="질문 ${qi + 1} 기타 직접 입력 답변">
            </div>` : ''}
        </div>
      </div>`;
  }

  function qcardOpenHtml(inter) {
    const questions = (Array.isArray(inter && inter.payload && inter.payload.questions) ? inter.payload.questions : []).slice(0, 10).filter(Boolean);
    const expiry = qcardExpiryLabel(inter);
    return `
      <div class="qcard" data-qcard="${esc(inter.interaction_id)}">
        <div class="qcard-head">
          <span class="qcard-badge">${esc(qcardBadgeLabel(inter.kind, 'open'))}</span>
          ${expiry ? `<span class="qcard-expiry">${esc(expiry)}</span>` : ''}
          <button type="button" class="qcard-dismiss" data-qcard-dismiss="${esc(inter.interaction_id)}" aria-label="질문 카드 무시하기" title="질문 카드 무시">×</button>
        </div>
        ${questions.length ? questions.map((q, qi) => qcardQuestionHtml(inter, q, qi)).join('') : `<div class="qcard-prompt">에이전트가 구조화된 질문을 요청했습니다. 아래에서 응답을 제출하거나 카드를 무시할 수 있습니다.</div>`}
        <button type="button" class="btn sm primary qcard-submit" data-qcard-submit="${esc(inter.interaction_id)}">응답 제출</button>
      </div>`;
  }

  function qcardReceiptHtml(inter) {
    const answered = String(inter.status || '') === 'answered';
    const rawAnswers = Array.isArray(inter.answers) ? inter.answers
      : (inter.answer && Array.isArray(inter.answer.answers) ? inter.answer.answers : []);
    const rows = rawAnswers.slice(0, 10).map((a, i) => {
      const labels = Array.isArray(a && a.selected_labels) && a.selected_labels.length
        ? a.selected_labels.filter(Boolean)
        : (Array.isArray(a && a.selected) ? a.selected.filter(Boolean) : []);
      const free = a && typeof a.other_text === 'string'
        ? a.other_text.trim()
        : (a && typeof a.free_text === 'string' ? a.free_text.trim() : '');
      const txt = [labels.join(', '), free].filter(Boolean).join(labels.length && free ? ' · ' : '') || '-';
      const hdr = (a && a.header) || `Q${(typeof a && a.question_index === 'number' ? a.question_index : i) + 1}`;
      return `<div class="qcard-receipt-row"><span class="qcard-chip">${esc(String(hdr))}</span><span class="qcard-receipt-txt">${esc(txt)}</span></div>`;
    }).join('');
    const doneAt = inter.answered_at || (inter.answer && inter.answer.answered_at) || inter.dismissed_at || inter.updated_at || inter.created_at;
    return `
      <div class="qcard qcard-done ${answered ? 'is-answered' : 'is-dismissed'}" data-qcard="${esc(inter.interaction_id)}">
        <div class="qcard-head">
          <span class="qcard-badge ${answered ? 'ok' : 'dim'}">${esc(qcardBadgeLabel(inter.kind, inter.status))}</span>
          <span class="qcard-done-time">${esc(fmtTimeAgo(doneAt))}</span>
        </div>
        ${answered ? `
          <div class="qcard-receipt">
            ${rows || '<div class="qcard-receipt-txt">응답 요약 없음</div>'}
            <div class="qcard-receipt-meta">${esc(String(inter.answered_by || (inter.answer && inter.answer.answered_by) || 'human'))} 응답 · ${esc(fmtTimeAgo(doneAt))}</div>
          </div>` : ''}
      </div>`;
  }

  function renderThreadInteractionsHtml(detail) {
    const interactions = (Array.isArray(detail && detail.interactions) ? detail.interactions : []).filter(x => x && x.interaction_id);
    if (!interactions.length) return '';
    const open = interactions.filter(x => !x.status || x.status === 'open');
    const done = interactions.filter(x => x.status === 'answered' || x.status === 'dismissed');
    const html = [
      ...open.map(qcardOpenHtml),
      ...done.map(qcardReceiptHtml)
    ].join('');
    return html ? `<div class="qcard-stack">${html}</div>` : '';
  }

  // =========================================================
  // BB-07: 다중 스레드 일괄 지시 모달 (openModal 재사용 — 모바일 시트/포커스 트랩 자동)
  // 부분 실패 복구: res.failed.length > 0이면 모달·지시 초안을 유지하고 delivered만 대상에서 제거.
  // =========================================================
  function bulkReplyFailedIds(res) {
    const failed = Array.isArray(res && res.failed) ? res.failed : [];
    return failed.map(f => {
      if (f && typeof f === 'object') return String(f.thread_id ?? f.id ?? '');
      return String(f);
    }).filter(Boolean);
  }

  function openBulkReplyModal(targetThreadIds) {
    let targets = (Array.isArray(targetThreadIds) ? targetThreadIds : []).filter(Boolean);
    const mode = { value: 'queue' };
    const pillHtml = () => targets.map(tid => {
      const thr = (state.threads || []).find(t => t.thread_id === tid);
      return `<span class="bulk-pill"><span class="bulk-pill-title">${esc(truncText(thr ? (thr.title || tid) : tid, 26))}</span><button type="button" class="bulk-pill-x" data-bulk-pill="${esc(tid)}" aria-label="${esc(truncText(thr ? (thr.title || tid) : tid, 30))} 대상에서 제거">✕</button></span>`;
    }).join('');
    const bodyHtml = `
      <div class="f-group full">
        <label class="f-label">대상 스레드 (<span id="bulkTargetCnt">${targets.length}</span>)</label>
        <div class="bulk-pills" id="bulkPillWrap">${pillHtml()}</div>
      </div>
      <div class="f-group full">
        <label class="f-label">전송 모드</label>
        <div class="bulk-modes" role="radiogroup" aria-label="일괄 지시 전송 모드">
          <button type="button" class="bulk-mode-pill active" data-bulk-mode="queue" role="radio" aria-checked="true">다음 턴 대기열<span class="bm-sub">queue · 에이전트 다음 턴에 반영</span></button>
          <button type="button" class="bulk-mode-pill" data-bulk-mode="steer" role="radio" aria-checked="false">즉시 방향 전환<span class="bm-sub">steer · 진행 중 작업 즉시 조정</span></button>
        </div>
      </div>
      <div class="f-group full">
        <label class="f-label" for="bulkMsgInput">지시 내용</label>
        <textarea id="bulkMsgInput" class="bulk-msg-input" rows="4" placeholder="선택한 스레드 에이전트에게 일괄 전송할 지시를 입력하세요... (예: 지금까지 논의를 요약하고 각 안건의 리스크를 정리해 올려줘)"></textarea>
      </div>
      <label class="wake-chk" for="chkBulkWake" title="각 스레드의 마지막 응답 에이전트를 깨워 즉시 반응을 유도합니다"><input type="checkbox" id="chkBulkWake" checked><span>마지막 응답 에이전트 깨우기</span></label>
      <div class="bulk-fail-list" id="bulkFailList" hidden></div>
    `;
    const syncPills = () => {
      const wrap = document.getElementById('bulkPillWrap');
      if (wrap) wrap.innerHTML = pillHtml();
      const cnt = document.getElementById('bulkTargetCnt');
      if (cnt) cnt.textContent = String(targets.length);
      wrap?.querySelectorAll('[data-bulk-pill]').forEach(xbtn => xbtn.addEventListener('click', () => {
        targets = targets.filter(t => t !== xbtn.dataset.bulkPill);
        state.bulkThreadIds = new Set(targets); // 레일 체크박스와 동기화
        syncPills();
      }));
    };
    openModal(`일괄 지시 작성 · ${targets.length}개 스레드`, bodyHtml, async () => {
      const body = (document.getElementById('bulkMsgInput')?.value || '').trim();
      if (!body) return toast('지시 내용을 입력하세요.', 'err');
      if (!targets.length) return toast('대상 스레드가 없습니다. 최소 1개 이상 선택하세요.', 'err');
      const notify = Boolean(document.getElementById('chkBulkWake')?.checked);
      const submitBtn = document.getElementById('btnSubmitModal');
      const origTxt = submitBtn ? submitBtn.textContent : '';
      if (submitBtn) { submitBtn.disabled = true; submitBtn.textContent = '전송 중...'; }
      try {
        const res = await api('/api/threads/bulk-reply', {
          method: 'POST',
          body: JSON.stringify({ thread_ids: targets, body, mode: mode.value, notify_last_agent: notify })
        });
        const failedIds = bulkReplyFailedIds(res);
        const deliveredRaw = Array.isArray(res && res.delivered) ? res.delivered : [];
        const deliveredIds = new Set(deliveredRaw.map(d => {
          if (d && typeof d === 'object') return String(d.thread_id ?? d.id ?? '');
          return String(d);
        }).filter(Boolean));
        if (failedIds.length > 0) {
          // 부분 실패 복구: 모달·지시 초안 유지, delivered만 대상 제거 → 실패 스레드만 남아 재전송 대기
          targets = targets.filter(tid => !deliveredIds.has(tid));
          state.bulkThreadIds = new Set(targets);
          syncPills();
          const failList = document.getElementById('bulkFailList');
          if (failList) {
            failList.hidden = false;
            failList.innerHTML = `<div class="bulk-fail-hdr">⚠ ${failedIds.length}건 전송 실패 — 실패 스레드만 대상에 남았습니다 (재전송 대기)</div>` + failedIds.map(fid => {
              const fObj = (Array.isArray(res.failed) ? res.failed : []).find(f => f && typeof f === 'object' && String(f.thread_id ?? f.id ?? '') === fid);
              const reason = fObj ? String(fObj.reason || fObj.error || '전송 실패') : '전송 실패';
              const thr = (state.threads || []).find(t => t.thread_id === fid);
              return `<div class="bulk-fail-row"><span class="mono">${esc(fid)}</span><span class="bulk-fail-title">${esc(truncText(thr ? (thr.title || '') : '', 24))}</span><span class="bulk-fail-why">${esc(reason)}</span></div>`;
            }).join('');
          }
          toast(`${deliveredIds.size}건 전송 완료 · ${failedIds.length}건 실패(재전송 대기)`, 'err');
          refreshAll().catch(() => {});
          return; // 모달 유지 — DO NOT close
        }
        state.bulkThreadMode = false;
        state.bulkThreadIds.clear();
        closeModal(true);
        toast(`${targets.length}개 스레드에 일괄 지시 전송 완료`, 'ok');
        await refreshAll();
      } finally {
        if (submitBtn) { submitBtn.disabled = false; submitBtn.textContent = origTxt || '저장'; }
      }
    });
    const submitBtn2 = document.getElementById('btnSubmitModal');
    if (submitBtn2) submitBtn2.textContent = '일괄 전송';
    state._modalCleanup = () => { // 모달 닫힘(취소/완료) 시 레일 체크박스를 state.bulkThreadIds와 재동기화
      try { if (state.tab === 'threads') renderThreadsView(document.getElementById('mainView')); } catch {}
    };
    document.querySelectorAll('#modalBody [data-bulk-mode]').forEach(btn => btn.addEventListener('click', () => {
      mode.value = btn.dataset.bulkMode || 'queue';
      document.querySelectorAll('#modalBody [data-bulk-mode]').forEach(b => {
        const on = b === btn;
        b.classList.toggle('active', on);
        b.setAttribute('aria-checked', on ? 'true' : 'false');
      });
    }));
    syncPills();
  }


  function parseThreadOptions(thr) {
    const raw = parseJsonSafe(thr && (thr.options_json ?? thr.options), []);
    if (!Array.isArray(raw)) return [];
    return raw.map((o, idx) => {
      if (typeof o === 'string') {
        return { id: `opt${idx + 1}`, label: o, detail: '', recommended: false };
      }
      return {
        id: String((o && (o.id || o.option_id)) || `opt${idx + 1}`),
        label: String((o && (o.label || o.title || o.name)) || `옵션 ${idx + 1}`),
        detail: String((o && (o.detail || o.effect || o.impact || o.description)) || ''),
        recommended: Boolean(o && o.recommended)
      };
    }).filter(o => o.label).slice(0, 5);
  }

  function threadDecisionProfile(thr, linkedTask) {
    const desc = String((thr && (thr.context_summary || thr.situation_summary || thr.description || thr.body)) || '').replace(/\s+/g, ' ').trim();
    const waitingRaw = String((thr && (thr.waiting_on || thr.waitingOn || thr.waiting_target)) || '').trim().toLowerCase();
    const explicitExternal = waitingRaw.includes('external') || waitingRaw.includes('외부');
    const explicitAgent = waitingRaw === 'agent';
    const needsHuman = !explicitExternal && !explicitAgent && Boolean(thr && (thr.status === 'needs_human' || waitingRaw === 'human' || waitingRaw === 'pm' || waitingRaw === '대표'));
    const waitingKind = needsHuman ? 'human' : (explicitExternal ? 'external' : 'agent');
    return {
      question: String((thr && (thr.decision_question || thr.key_question || thr.question)) || (thr && thr.title) || '').trim(),
      summary: desc,
      waitingKind,
      waitingReason: String((thr && (thr.waiting_reason || thr.waitingReason)) || '').trim(),
      waitingLabel: waitingKind === 'human' ? '대표(PM)' : waitingKind === 'external' ? '외부 응답자' : resolvePeerDisplayName((thr && (thr.waiting_on || thr.created_by)) || (linkedTask && linkedTask.assignee_id) || '에이전트', linkedTask),
      recommendation: String((thr && (thr.recommendation || thr.recommended_option || thr.agent_recommendation)) || '').trim(),
      approveEffect: String((thr && (thr.approve_effect || thr.approval_effect)) || '승인 시 제안안대로 진행하고 관련 에이전트에게 즉시 전파됩니다.').trim(),
      evidence: String((thr && (thr.evidence || thr.evidence_ref || thr.reference)) || '').trim(),
      options: parseThreadOptions(thr)
    };
  }

  function renderDecisionOptionsHtml(prof, radioName = 'dbriefOpt') {
    const opts = (prof && Array.isArray(prof.options)) ? prof.options : [];
    if (!opts.length) return '';
    const defaultOptIdx = Math.max(0, opts.findIndex(o => o.recommended));
    return `
      <div class="db-section-label">선택지</div>
      <div class="db-opts" role="radiogroup" aria-label="결정 선택지">${opts.map((o, i) => {
        const isDefault = i === defaultOptIdx;
        return `<label class="db-opt db-opt-radio"><input type="radio" name="${esc(radioName)}" value="${esc(o.id)}" data-opt-label="${esc(o.label)}" ${isDefault ? 'checked' : ''}><span><b>${esc(o.label)}</b>${o.recommended ? ' <span class="badge ok">★ 추천</span>' : ''}${o.detail ? `<small>${esc(o.detail)}</small>` : ''}</span></label>`;
      }).join('')}</div>`;
  }

  function renderInlineDecisionBriefHtml(thr, gate, linkedTask, linkedArea, visibleMsgs) {
    const prof = threadDecisionProfile(thr, linkedTask);
    const areaNames = resolveAreaNames(thr);
    const areaPill = linkedArea
      ? `<span class="badge cyan db-area-pill">영역 ${esc(linkedArea.name || linkedArea.area_id)}</span>`
      : (areaNames.length ? `<span class="badge cyan db-area-pill">영역 ${esc(areaNames[0])}</span>` : '');
    const calmWait = gate.kind === 'thread_resolve' && (gate.waitingOn === 'external' || gate.waitingOn === 'agent');
    const waitBadge = gate.kind === 'task_proposal'
      ? '<span class="db-badge">' + icoSvg('user', 12) + ' 작업 제안 승인 대기</span>'
      : gate.kind === 'member_check'
        ? (gate.isMeDone
          ? '<span class="db-badge db-human">' + icoSvg('user', 12) + ' 팀원이 다 했대요</span>'
          : '<span class="db-badge db-human">' + icoSvg('shield', 12) + ' 팀원 검증 확인 필요</span>')
        : calmWait
          ? (gate.waitingOn === 'external'
            ? '<span class="db-badge db-calm">⏳ 외부 응답 대기 중</span>'
            : '<span class="db-badge db-calm">' + icoSvg('gear', 12) + ' 에이전트 작업 중</span>')
          : prof.waitingKind === 'human'
            ? '<span class="db-badge db-human">' + icoSvg('user', 12) + ' 대표 결정 필요</span>'
            : prof.waitingKind === 'external'
              ? '<span class="db-badge db-calm">⏳ 외부 응답 대기 중</span>'
              : '<span class="db-badge db-calm">' + icoSvg('gear', 12) + ' 에이전트 작업 중</span>';
    const impacts = areaNames.length ? areaNames : ['공통 영역'];
    const optionHtml = renderDecisionOptionsHtml(prof, 'dbriefOpt');
    const evidenceSafe = safeHttpUrl(prof.evidence);
    const evidenceHtml = prof.evidence ? `
      <div class="db-evidence">${evidenceSafe ? `<a class="badge cyan" href="${esc(evidenceSafe)}" target="_blank" rel="noopener noreferrer">근거 열기 ↗</a>` : `<span class="badge">근거: ${esc(truncText(prof.evidence, 54))}</span>`}</div>` : '';
    const unstructuredHuman = gate.kind === 'thread_resolve' && !calmWait && prof.waitingKind === 'human' && !thr?.decision_question && prof.options.length === 0 && !thr?.approve_effect;
    const latestReport = String((Array.isArray(visibleMsgs) && visibleMsgs.length ? visibleMsgs[visibleMsgs.length - 1]?.body : '') || thr?.title || '').replace(/\s+/g, ' ').trim();
    const missingHtml = unstructuredHuman ? `
      <div class="db-section-label">최근 보고 내용</div>
      <div class="db-body">${esc(truncText(latestReport, 240))}</div>
      <div class="db-missing-warn" role="note">에이전트가 구체적인 결정 질문·선택지를 아직 등록하지 않았습니다.</div>` : '';
    const approveEffectText = gate.kind === 'member_check'
      ? (gate.isMeDone
        ? '확인했어요를 누르면 이 할일이 완료로 처리돼요. 고칠 점이 있으면 아래에서 돌려보낼 수 있어요.'
        : '확인 버튼으로 과제 상세를 열어 증거를 검토하고, 문제가 없으면 과제를 완료로 전환할 수 있습니다.')
      : unstructuredHuman && !thr?.approve_effect && !thr?.approval_effect
        ? '미등록 — 아래 버튼으로 에이전트에 선택지·효과 정리를 요청하거나 직접 결론을 입력하세요.'
        : prof.approveEffect;
    const waitReason = String(prof.waitingReason || prof.summary || prof.question || gate.headline || '').trim();
    const waitBox = calmWait
      ? `<div class="db-wait-box"><b>대기 사유:</b> ${esc(truncText(waitReason, 240) || '외부 응답·승인 대기 중')}</div>`
      : `<div class="db-wait-box"><b>대기 대상:</b> ${esc(prof.waitingLabel)} · ${prof.waitingKind === 'human' ? '사람의 승인 또는 보류가 필요합니다.' : '아직 사람이 즉시 개입하지 않아도 되는 대기 상태입니다.'}</div>`;
    const isProposalGate = gate.kind === 'task_proposal' || gate.kind === 'area_approval';
    const approveLabel = unstructuredHuman
      ? '직접 결론 입력·확정'
      : calmWait
        ? '해결 완료 처리'
        : gate.kind === 'blocked_task'
          ? '답하고 풀기'
          : (prof.options.length > 0 && gate.kind === 'thread_resolve' ? '선택한 안으로 확정' : gate.approveLabel);
    const openAdrAttr = (unstructuredHuman || calmWait) ? ' data-open-adr="1"' : '';
    return `
      <div class="decision-brief${calmWait ? ' wait-card-external' : ''}" id="inlineWaitCard">
        <div class="db-badge-row">${waitBadge}${areaPill}</div>
        <div class="db-title">핵심 요약</div>
        <div class="db-q-label">핵심 결정 질문</div>
        <div class="db-question">${esc(prof.question || gate.headline)}</div>
        ${prof.summary ? `<div class="db-section-label">현재 상황</div><div class="db-body">${esc(truncText(prof.summary, 260))}</div>` : `<div class="db-body">${esc(gate.headline)}</div>`}
        ${waitBox}
        <div class="db-meta-grid">
          <div class="db-meta-cell"><span class="db-meta-k">영향 범위</span><div class="db-impact-pills">${impacts.map(a => `<span class="badge">${esc(a)}</span>`).join('')}</div></div>
          <div class="db-meta-cell"><span class="db-meta-k">승인 후 효과</span><div class="db-meta-v">${esc(approveEffectText)}</div></div>
        </div>
        ${optionHtml}
        ${prof.recommendation ? `<div class="db-reco"><b>에이전트 권고:</b> ${esc(prof.recommendation)}</div>` : ''}
        ${evidenceHtml}
        ${missingHtml}
        <div class="db-actions">
          ${(prof.waitingKind !== 'human' || calmWait) ? `<button type="button" class="btn sm" id="btnWaitSwitchHuman">대표 결정으로 전환</button>` : ''}
          ${unstructuredHuman ? (() => { const briefPending = Boolean(state.briefReqInFlight && thr && state.briefReqInFlight.has(thr.thread_id)); return `<button type="button" class="btn sm primary" id="btnRequestDecisionBrief"${briefPending ? ' disabled' : ''}>${briefPending ? '요청 전송 중...' : '에이전트에 정리 요청'}</button><button type="button" class="btn sm ghost" id="btnMarkExternalWait">외부 대기</button>`; })() : ''}
          <button type="button" class="btn sm ${unstructuredHuman ? '' : 'primary'}" id="btnInlineApprove" data-gate-kind="${esc(gate.kind)}" data-gate-target="${esc(gate.targetId)}"${gate.isMeDone ? ' data-me-done="1"' : ''}${openAdrAttr}>${esc(approveLabel)}</button>
          <button type="button" class="btn sm danger-outline" id="btnInlineRejectToggle">${isProposalGate ? '안 할래요' : '반려'}</button>
          <button type="button" class="btn sm ghost" id="btnInlineSnooze">1시간 보류</button>
        </div>
        <div class="wait-reject-box db-wait-reject" id="inlineRejectBox" hidden>
          <input type="text" id="inlineRejectInput" placeholder="${isProposalGate ? '안 할래요 이유를 적어 주세요 (선택)' : '반려 사유 또는 수정 요청을 입력하세요...'}">
          <button type="button" class="btn sm danger" id="btnInlineRejectSubmit" data-gate-kind="${esc(gate.kind)}" data-gate-target="${esc(gate.targetId)}">${isProposalGate ? '안 할래요 확정' : '반려 전송'}</button>
        </div>
      </div>`;
  }

  function renderThreadsRoomHtml() {
    const triage = loadThreadTriagePrefs();
    const legacyCatMap = { immediate: 'needs_reply', gate: 'needs_reply', cross: 'discussing' };
    const rawCat = legacyCatMap[state.roomCategory] || state.roomCategory || 'all';
    state.roomCategory = ['all', 'needs_reply', 'discussing', 'resolved'].includes(rawCat) ? rawCat : 'all';
    state.roomAreaFilter = state.roomAreaFilter || '';
    state.roomKindFilter = state.roomKindFilter || 'all';
    const threads = state.threads.filter(t => matchSearch(t.thread_id, t.title, t.area_name, t.task_id));
    const roomAreaOptions = Array.from(new Set(
      threads.flatMap(t => resolveAreaNames(t)).concat((state.areas || []).map(a => a.name).filter(Boolean))
    )).sort();

    const isNeedsReply = t => {
      if (t.status === 'resolved' || t.status === 'deferred') return false;
      return t.status === 'needs_human' || t.severity === 'critical' || t.kind === 'blocker'
        || (state.inbox || []).some(ib => ib.ref_id === t.thread_id || (t.task_id && ib.ref_id === t.task_id));
    };
    const isResolvedThr = t => t.status === 'resolved' || t.status === 'deferred';
    const matchRoomCategory = t => {
      if (state.roomCategory === 'needs_reply') return isNeedsReply(t);
      if (state.roomCategory === 'discussing') return !isResolvedThr(t) && !isNeedsReply(t);
      if (state.roomCategory === 'resolved') return isResolvedThr(t);
      return true;
    };
    const matchRoomArea = t => {
      if (!state.roomAreaFilter) return true;
      return resolveAreaNames(t).includes(state.roomAreaFilter) || String(t.area_id || '') === state.roomAreaFilter;
    };
    const matchRoomKind = t => {
      if (state.roomKindFilter === 'all') return true;
      return String(t.kind || 'discussion') === state.roomKindFilter;
    };

    const catCounts = {
      all: threads.filter(t => matchRoomArea(t) && matchRoomKind(t)).length,
      needs_reply: threads.filter(t => isNeedsReply(t) && matchRoomArea(t) && matchRoomKind(t)).length,
      discussing: threads.filter(t => !isResolvedThr(t) && !isNeedsReply(t) && matchRoomArea(t) && matchRoomKind(t)).length,
      resolved: threads.filter(t => isResolvedThr(t) && matchRoomArea(t) && matchRoomKind(t)).length,
    };

    const baseFiltered = threads.filter(t => matchRoomCategory(t) && matchRoomArea(t) && matchRoomKind(t));
    const decisionWeight = t => {
      if (t.status === 'needs_human' || t.kind === 'blocker') return 0;
      if (t.kind === 'risk' || t.severity === 'critical') return 1;
      if (t.kind === 'decision' || t.kind === 'agreement') return 2;
      if (t.status === 'resolved' || t.status === 'deferred') return 5;
      return 3;
    };
    const sortThreads = arr => [...arr].sort((a, b) => {
      const pinDiff = Number(triage.pinned.has(b.thread_id)) - Number(triage.pinned.has(a.thread_id));
      if (pinDiff !== 0) return pinDiff;
      const urgencyDiff = decisionWeight(a) - decisionWeight(b);
      if (urgencyDiff !== 0) return urgencyDiff;
      return Number(b.updated_at || b.created_at || 0) - Number(a.updated_at || a.created_at || 0);
    });
    const activeThreadsList = sortThreads(baseFiltered.filter(t => !triage.snoozed[t.thread_id]));
    const snoozedThreadsList = sortThreads(baseFiltered.filter(t => Boolean(triage.snoozed[t.thread_id])));
    const filteredThreads = [...activeThreadsList, ...snoozedThreadsList];

    let activeThr = threads.find(t => t.thread_id === state.activeThreadId) || activeThreadsList[0] || snoozedThreadsList[0] || threads[0] || null;
    if (activeThr && state.activeThreadId !== activeThr.thread_id) {
      state.activeThreadId = activeThr.thread_id;
    }
    if (activeThr) markThreadRead(activeThr.thread_id);

    const detail = activeThr ? state.threadDetails[activeThr.thread_id] : null;
    const thrObj = detail?.thread || activeThr;
    const comments = detail?.comments || [];
    const linkedTask = thrObj?.task_id ? state.tasks.find(x => x.task_id === thrObj.task_id) : null;
    const linkedArea = thrObj?.area_id ? state.areas.find(x => x.area_id === thrObj.area_id || x.name === thrObj.area_name) : null;
    const audits = thrObj?.task_id ? (state.taskAudits[thrObj.task_id] || []) : [];

    // v0.2.8 item 14: 지어낸 가짜 팀원(a1-coder, mac-coder 등) 제거
    const displayPeers = allPeerMembers();

    const impactAreas = thrObj ? resolveAreaNames(thrObj) : [];
    const waitingOn = String(thrObj?.waiting_on || '').toLowerCase() || (thrObj?.status === 'needs_human' ? 'human' : 'none');
    const waitingUnresolved = Boolean(thrObj) && thrObj.status !== 'resolved' && thrObj.status !== 'deferred';
    const waitingIsExternal = waitingUnresolved && waitingOn === 'external';
    const waitingIsAgent = waitingUnresolved && waitingOn === 'agent';
    const waitingReason = String(thrObj?.waiting_reason || '').replace(/\s+/g, ' ').trim();
    const waitingStatusText = waitingIsExternal
      ? `⏳ 외부 대기${waitingReason ? ` — ${truncText(waitingReason, 42)}` : ''}`
      : waitingIsAgent
        ? `에이전트 하는 중${waitingReason ? ` — ${truncText(waitingReason, 42)}` : ''}`
        : '';
    const statusPill = !thrObj ? ''
      : (thrObj.status === 'resolved' || thrObj.status === 'deferred') ? `<span class="badge ok">${icoSvg('check', 11)} 결정 확정</span>`
      : waitingIsExternal ? `<span class="badge warn" title="${esc(waitingReason || '외부 응답·승인 대기 중')}">${esc(waitingStatusText)}</span>`
      : waitingIsAgent ? `<span class="badge indigo" title="${esc(waitingReason || '에이전트 작업 하는 중')}">${esc(waitingStatusText)}</span>`
      : (thrObj.severity === 'critical' || thrObj.status === 'needs_human') ? `<span class="badge danger">${icoSvg('alert', 11)} 답이 필요함</span>`
      : `<span class="badge indigo">${icoSvg('chat', 11)} 이야기 중</span>`;
    const mobStatusChip = !thrObj ? { cls: 'indigo', txt: icoSvg('chat', 11) + ' 이야기 중' }
      : (thrObj.status === 'resolved' || thrObj.status === 'deferred') ? { cls: 'ok', txt: icoSvg('check', 11) + ' 결정 확정' }
      : waitingIsExternal ? { cls: 'warn', txt: waitingStatusText }
      : waitingIsAgent ? { cls: 'indigo', txt: waitingStatusText }
      : (thrObj.severity === 'critical' || thrObj.status === 'needs_human') ? { cls: 'danger', txt: icoSvg('alert', 11) + ' 답이 필요함' }
      : { cls: 'indigo', txt: icoSvg('chat', 11) + ' 이야기 중' };

    // v0.2.8 item 14: 내용 없는 결정에 지어낸 문장·가짜 작성자 제거 → "내용이 없어요"
    const streamMsgs = [];
    if (thrObj) {
      const rootBody = String(thrObj.description || thrObj.body || '').trim();
      const rootAuthorRaw = String(thrObj.created_by || '').trim();
      streamMsgs.push({
        key: `${thrObj.thread_id}:root`,
        author: rootAuthorRaw || '작성자 없음',
        rawAuthor: rootAuthorRaw || 'system',
        role: `${thrObj.area_name || thrObj.area_id || '공통'} · 발제`,
        at: thrObj.created_at,
        body: rootBody || '내용이 없어요',
        isRoot: true,
        isEmptyBody: !rootBody
      });
      comments.forEach((c, idx) => {
        const isHuman = String(c.author || '').toLowerCase() === 'human' || c.author === '대표';
        const peerInfo = displayPeers.find(p => p.peer_id === c.author);
        streamMsgs.push({
          key: `${thrObj.thread_id}:c:${c.comment_id || idx}`,
          author: isHuman ? '대표' : (c.author || '에이전트'),
          rawAuthor: c.author || 'agent',
          role: isHuman ? '사람 · 결정' : `${peerInfo?.host_name || '컴퓨터'} · ${humanRoleLabel(peerInfo?.role || 'coder')}`,
          at: c.created_at,
          body: c.body || '내용이 없어요',
          isHuman
        });
      });
    }

    const visibleMsgs = state.roomPeerFilter
      ? streamMsgs.filter(m => String(m.rawAuthor || m.author).toLowerCase().includes(state.roomPeerFilter.toLowerCase()) || String(m.body).toLowerCase().includes(`@${state.roomPeerFilter.toLowerCase()}`))
      : streamMsgs;

    const approvalGate = findInlineApprovalGate(thrObj, linkedTask, linkedArea);
    const showDecisionCard = Boolean(approvalGate);
    const mentionAreas = [...new Set([...state.areas.map(a => a.name).filter(Boolean)])].slice(0, 7);

    const mobRoomPane = thrObj && state.mobRoomPane === 'detail' ? 'detail' : 'list';
    const isActPin = thrObj ? triage.pinned.has(thrObj.thread_id) : false;
    const isActSnoozed = thrObj ? Boolean(triage.snoozed[thrObj.thread_id]) : false;
    const tldrSummary = String(thrObj?.resolution || thrObj?.description || thrObj?.body || '').replace(/\s+/g, ' ').trim();
    const tldrImpact = [
      impactAreas.length ? impactAreas.join(', ') : '',
      linkedTask ? (linkedTask.title || '관련 할일') : '',
      linkedTask?.pr_number ? `PR #${linkedTask.pr_number}` : ''
    ].filter(Boolean).join(' · ') || '공통 영역';
    const tldrNeed = !thrObj ? '결정 선택 대기'
      : (thrObj.status === 'resolved' || thrObj.status === 'deferred') ? '결정 끝남'
      : (waitingIsExternal || waitingIsAgent) ? waitingStatusText
      : (thrObj.status === 'needs_human' || thrObj.severity === 'critical' || thrObj.kind === 'blocker') ? '답이 필요함'
      : '이야기 중';
    const tldrCompact = `${thrObj?.title || '결정'} · ${tldrNeed}`;

    const renderRoomThreadRow = t => {
      const isAct = activeThr && activeThr.thread_id === t.thread_id;
      const isCrit = t.severity === 'critical' || t.status === 'needs_human';
      const isRes = t.status === 'resolved' || t.status === 'deferred';
      const isPin = triage.pinned.has(t.thread_id);
      const isSnoozed = Boolean(triage.snoozed[t.thread_id]);
      const isUnread = !isAct && Number(t.updated_at || t.created_at || 0) > Number(triage.read[t.thread_id] || 0);
      const areasArr = resolveAreaNames(t);
      const areaLbl = areasArr[0] || '';
      const kindLbl = uxiThreadKindLabel(t.kind);
      const snippet = isRes && t.resolution
        ? `정한 내용: ${String(t.resolution).replace(/\s+/g, ' ').trim()}`
        : String(t.description || t.body || '').replace(/\s+/g, ' ').trim();
      const timeLbl = fmtTimeAgo(t.updated_at || t.created_at);
      const isBulkChecked = state.bulkThreadIds.has(t.thread_id);
      return `
        <div class="room-sub-row ${state.bulkThreadMode ? 'bulk-on' : ''}">
          ${state.bulkThreadMode ? `<label class="bulk-thr-check" title="${esc(t.title)} 일괄 선택"><input type="checkbox" data-bulk-thread="${esc(t.thread_id)}" ${isBulkChecked ? 'checked' : ''} aria-label="${esc(truncText(t.title, 30))} 선택"></label>` : ''}
          <div class="room-quick-tri">
            <button type="button" class="tri-mini-btn ${isPin ? 'on' : ''}" data-tri-pin="${esc(t.thread_id)}" title="${isPin ? '고정 해제' : '위에 고정'}" aria-label="결정 고정 토글">${isPin ? '★' : '☆'}</button>
            <button type="button" class="tri-mini-btn ${isSnoozed ? 'on' : ''}" data-tri-snooze="${esc(t.thread_id)}" title="${isSnoozed ? '미루기 해제' : '1시간 미루기'}" aria-label="결정 미루기">${icoSvg('snooze', 12)}</button>
          </div>
          <button type="button" class="ch-btn ${isAct ? 'active' : ''}" data-room-thread="${esc(t.thread_id)}" data-thread-id="${esc(t.thread_id)}">
            <span class="room-thr-row-top">
              <span class="ch-left">
                ${isUnread ? '<span class="unread-dot" title="새 업데이트"></span>' : `<span class="dot ${isRes ? 'ok' : isCrit ? 'danger' : 'warn'}" style="width:7px;height:7px;flex-shrink:0"></span>`}
                <span class="ch-title">${isPin ? '★ ' : ''}${esc(t.title)}</span>
              </span>
              <span class="ch-cnt tabular-nums">${t.comment_count || 0}</span>
            </span>
            <span class="mob-thr-meta">
              <span class="badge ${isCrit ? 'danger' : isRes ? 'ok' : 'indigo'}">${esc(kindLbl)}</span>
              ${areaLbl ? `<span class="mob-thr-area-pill">${esc(areasArr.length >= 2 ? `영향: ${areasArr.join(', ')}` : areaLbl)}</span>` : ''}
              ${snippet ? `<span class="mob-thr-snip">${esc(truncText(snippet, 48))}</span>` : ''}
              <span class="mob-thr-time tabular-nums">${esc(timeLbl)}</span>
            </span>
          </button>
        </div>
      `;
    };

    return `
      <div class="room-shell" data-mob-room="${mobRoomPane}">
        <aside class="room-rail">
          <div class="room-rail-scroll">
            <div class="room-rail-sec room-ch-sec">
              <div class="room-rail-hdr"><span>거르기</span><span class="mono tabular-nums">${filteredThreads.length}</span></div>
              <div class="room-ch-list mob-scroll-strip" role="tablist" aria-label="대화 거르기" style="display:flex;flex-wrap:wrap;gap:4px">
                <button type="button" class="ch-btn ${state.roomCategory === 'all' ? 'active' : ''}" data-room-cat="all">
                  <span class="ch-left"><span class="ch-title">전체</span></span>
                  <span class="ch-cnt tabular-nums">${catCounts.all}</span>
                </button>
                <button type="button" class="ch-btn ${state.roomCategory === 'needs_reply' ? 'active' : ''}" data-room-cat="needs_reply">
                  <span class="ch-left"><span class="ch-title">답이 필요함</span></span>
                  <span class="ch-cnt tabular-nums ${catCounts.needs_reply ? 'crit' : ''}">${catCounts.needs_reply}</span>
                </button>
                <button type="button" class="ch-btn ${state.roomCategory === 'discussing' ? 'active' : ''}" data-room-cat="discussing">
                  <span class="ch-left"><span class="ch-title">이야기 중</span></span>
                  <span class="ch-cnt tabular-nums">${catCounts.discussing}</span>
                </button>
                <button type="button" class="ch-btn ${state.roomCategory === 'resolved' ? 'active' : ''}" data-room-cat="resolved">
                  <span class="ch-left"><span class="ch-title">끝난 결정</span></span>
                  <span class="ch-cnt tabular-nums ${catCounts.resolved ? 'ok' : ''}">${catCounts.resolved}</span>
                </button>
                <select id="roomAreaFilterSel" class="btn sm" aria-label="영역 고르기" style="width:100%;margin-top:2px">
                  <option value="">전체 영역</option>
                  ${roomAreaOptions.map(a => `<option value="${esc(a)}" ${state.roomAreaFilter === a ? 'selected' : ''}>${esc(a)}</option>`).join('')}
                </select>
              </div>
            </div>

            <div class="room-rail-sec room-sub-sec">
              <div class="room-rail-hdr bulk-hdr"><span>대화 목록 (${activeThreadsList.length})</span><button type="button" class="btn xs ${state.bulkThreadMode ? 'active' : ''}" id="btnToggleBulkThreads" aria-pressed="${state.bulkThreadMode ? 'true' : 'false'}" title="여러 결정을 골라 한 번에 지시를 보냅니다">${state.bulkThreadMode ? '선택 취소' : '여럿 고르기'}</button></div>
              ${activeThreadsList.map(renderRoomThreadRow).join('') || '<div class="muted" style="font-size:12px;padding:12px;text-align:center">조건에 맞는 대화가 없어요</div>'}
              ${snoozedThreadsList.length ? `
                <details class="thr-snoozed-fold" style="margin-top:8px">
                  <summary style="cursor:pointer;font-size:12px;padding:6px 4px;color:var(--soft)">미룬 결정 ${snoozedThreadsList.length}개</summary>
                  <div style="display:flex;flex-direction:column;gap:4px;margin-top:4px">
                    ${snoozedThreadsList.map(renderRoomThreadRow).join('')}
                  </div>
                </details>
              ` : ''}
              ${state.bulkThreadMode ? `
                <div class="bulk-rail-bar" role="group" aria-label="여럿 고르기 동작">
                  <span class="bulk-rail-cnt tabular-nums" id="bulkRailCnt">${state.bulkThreadIds.size}개 선택</span>
                  <button type="button" class="btn sm primary" id="btnBulkCompose" ${state.bulkThreadIds.size ? '' : 'disabled'}>일괄 지시</button>
                  <button type="button" class="btn sm" id="btnBulkCancel">취소</button>
                </div>
              ` : ''}
              ${state.bulkThreadMode ? '' : '<button type="button" class="btn xs" id="btnRailNewChannel" style="margin-top:6px;width:100%">+ 새 결정 열기</button>'}
            </div>

            <div class="room-rail-sec">
              <details class="uxi-dm-collapse">
                <summary><span>에이전트 부르기 (${displayPeers.length})</span></summary>
                <div style="display:flex;flex-direction:column;gap:3px;padding-top:3px">
                  ${displayPeers.length ? displayPeers.map(p => {
                    const isAct = state.roomPeerFilter === p.peer_id;
                    const mp = resolveMemberHostPresence(p);
                    const online = mp.presence === 'online';
                    const presLbl = mp.presence === 'online'
                      ? '연결됨'
                      : mp.presence === 'slow'
                        ? '응답 느림'
                        : mp.presence === 'silent'
                          ? (mp.silentMinutes !== null ? `${mp.silentMinutes}분째 신호 없음` : '신호 없음')
                          : mp.presence === 'revoked'
                            ? '해지됨'
                            : '신호 없음';
                    const peerLabel = p.display_name || p.peer_id;
                    return `
                      <button type="button" class="peer-dm-btn ${isAct ? 'active' : ''}" data-room-peer="${esc(p.peer_id)}">
                        ${agentAvatarHtml(p.peer_id, 26, true, online)}
                        <div class="peer-dm-meta">
                          <div class="peer-dm-name"><span>${esc(peerLabel)}</span><span class="mono muted" style="font-size:9.5px">${esc(p.host_name || '')}</span></div>
                          <div class="peer-dm-sub">${esc(humanRoleLabel(p.role || 'coder'))} · ${esc(presLbl)}</div>
                        </div>
                      </button>
                    `;
                  }).join('') : '<div class="muted" style="font-size:12px;padding:8px 4px">아직 팀원이 없어요</div>'}
                </div>
              </details>
            </div>
          </div>
        </aside>

        <section class="room-main">
          ${thrObj ? `
            <div class="mob-room-detail-bar">
              <button type="button" class="btn sm" id="btnMobRoomBack" aria-label="스레드 목록으로 돌아가기">← 목록</button>
              <span class="mob-room-status-chip ${mobStatusChip.cls}" aria-label="스레드 상태">${mobStatusChip.txt}</span>
              <div style="display:flex;gap:4px;flex-shrink:0">
                <button type="button" class="mob-ico-btn" data-tri-pin="${esc(thrObj.thread_id)}" aria-label="${isActPin ? '핀 해제' : '핀 고정'}" aria-pressed="${isActPin ? 'true' : 'false'}">${isActPin ? '★' : '☆'}</button>
                <button type="button" class="mob-ico-btn" data-tri-snooze="${esc(thrObj.thread_id)}" aria-label="${isActSnoozed ? '스누즈 해제' : '1시간 스누즈'}" aria-pressed="${isActSnoozed ? 'true' : 'false'}">${icoSvg('snooze', 13)}</button>
              </div>
            </div>
            <header class="room-head">
              <div class="room-head-top">
                <div class="room-title-grp">
                  <h3 class="room-title"># ${esc(resolveAreaNames(thrObj)[0] || 'core')} · ${esc(thrObj.title)}</h3>
                  ${statusPill}
                </div>
                <div class="room-head-right">
                  <button type="button" class="btn xs ghost" data-toggle-thread-logs aria-pressed="${state.threadShowLogs ? 'true' : 'false'}">${state.threadShowLogs ? '세부 로그 숨기기' : '세부 로그 보기'}</button>
                  <button type="button" class="btn xs emerald" id="btnToggleAdrDrawer">결정 요약 · 확정</button>
                </div>
              </div>
              <details class="mob-room-meta-acc"${isMobileViewport() ? '' : ' open'}>
                <summary>안건 정보</summary>
                <div class="mob-room-meta-body">
                  <div class="room-head-sub">
                    <div style="display:flex;align-items:center;gap:6px;flex-wrap:wrap;min-width:0">
                      ${impactAreas.length ? `<span class="badge cyan">${esc(impactAreas.join(' ↔ '))}</span>` : ''}
                      ${linkedTask ? `<button type="button" class="md-ref-chip" data-md-task="${esc(linkedTask.task_id)}" title="연결된 할일 상세 열기">할일 · ${esc(truncText(linkedTask.title || '상세', 28))} ↗</button>` : ''}
                      ${linkedArea ? `<button type="button" class="md-ref-chip" data-md-area="${esc(linkedArea.area_id)}" title="연결된 영역 인스펙터 열기">영역 ${esc(linkedArea.name)} ↗</button>` : ''}
                      ${state.roomPeerFilter ? `<button type="button" class="badge warn" id="btnClearPeerFilter" style="cursor:pointer">필터: ${esc(state.roomPeerFilter)} ✕</button>` : ''}
                    </div>
                  </div>
                  ${thrObj.resolution ? `
                    <div class="adr-confirmed-card">
                      <div style="display:flex;justify-content:space-between;align-items:center;gap:8px">
                        <span class="badge ok">✓ 확정됨</span>
                        <span class="mono muted" style="font-size:11px">${esc(resolvePeerDisplayName(thrObj.decided_by || 'human'))} · ${esc(fmtTimeAgo(thrObj.resolved_at || thrObj.updated_at))}</span>
                      </div>
                      <div style="font-weight:600;line-height:1.4">${esc(thrObj.resolution)}</div>
                    </div>
                  ` : ''}
                </div>
              </details>
              ${thrObj.status !== 'resolved' && !showDecisionCard ? `
                <div class="mob-adr-action-bar" role="group" aria-label="빠른 결정 액션">
                  <button type="button" class="btn sm emerald" id="btnMobAdrApprove" data-mob-adr-tid="${esc(thrObj.thread_id)}">✓ 승인</button>
                  <button type="button" class="btn sm amber" id="btnMobAdrHold" data-mob-adr-tid="${esc(thrObj.thread_id)}">${icoSvg('clock', 12)} 보류</button>
                  <button type="button" class="btn sm primary" id="btnMobAdrResolve" data-mob-adr-tid="${esc(thrObj.thread_id)}">해결</button>
                </div>
              ` : ''}
            </header>

            <div class="thr-tldr-card${showDecisionCard ? ' is-brief-active' : ''}" role="region" aria-label="안건 결단 요약">
              <div class="thr-tldr-line"><b>핵심</b><span title="${esc(tldrCompact)}">${esc(tldrCompact)}</span></div>
              <div class="thr-tldr-grid">
                <div class="thr-tldr-cell">
                  <span class="thr-tldr-label">핵심 쟁점</span>
                  <div class="thr-tldr-text" title="${esc(tldrSummary || thrObj.title)}">${esc(truncText(tldrSummary || thrObj.title, 118))}</div>
                </div>
                <div class="thr-tldr-cell">
                  <span class="thr-tldr-label">영향 범위</span>
                  <div class="thr-tldr-text" title="${esc(tldrImpact)}">${esc(tldrImpact)}</div>
                </div>
                <div class="thr-tldr-cell">
                  <span class="thr-tldr-label">현재 상태 · 필요 결정</span>
                  <div class="thr-tldr-text">${esc(tldrNeed)}</div>
                  <div class="thr-tldr-actions">
                    ${linkedTask ? `<button type="button" class="btn xs" data-tldr-task="${esc(linkedTask.task_id)}">관련 할일 보기</button>` : `<button type="button" class="btn xs" data-tldr-new-task="1">할일로 등록</button>`}
                    <button type="button" class="btn xs ghost" data-toggle-thread-logs aria-pressed="${state.threadShowLogs ? 'true' : 'false'}">${state.threadShowLogs ? '로그 숨기기' : '세부 로그 보기'}</button>
                  </div>
                </div>
              </div>
            </div>

            <div class="room-stream" id="roomStream">
              ${visibleMsgs.map((m, idx) => {
                const receipt = buildWorkReceiptSteps(m.rawAuthor || m.author, thrObj, linkedTask, m.isRoot ? audits : []);
                const rx = getReactions(m.key, idx);
                const isSysMsg = String(m.rawAuthor || m.author || '').toLowerCase() === 'teamd';
                return `
                  <article class="msg-row ${m.isHuman ? 'human' : ''} ${isSysMsg ? 'sys-msg' : ''}">
                    ${agentAvatarHtml(m.isHuman ? 'human' : (m.rawAuthor || m.author), 32, !m.isHuman, true)}
                    <div class="msg-body-col">
                      <div class="msg-meta">
                        <span class="msg-author">${esc(m.author)}</span>
                        <span class="msg-role">${esc(m.role)}</span>
                        <span class="msg-time">${esc(fmtClockTime(m.at) || fmtTimeAgo(m.at))}</span>
                      </div>
                      ${receipt && state.threadShowLogs ? `
                        <details class="tucano-receipt">
                          <summary><span class="rc-chev">▸</span> ⌄ ${receipt.count} steps · ${receipt.secs}s</summary>
                          <div class="tucano-steps">
                            ${receipt.steps.map(st => `<div class="tucano-step"><span class="tucano-step-ok">✓</span><span>${esc(st.label)}</span></div>`).join('')}
                          </div>
                        </details>
                      ` : ''}
                      <div class="msg-bubble">${renderMarkdownLite(m.body)}</div>
                      <div class="msg-reacts">
                        ${rx.agree > 0 ? `<button type="button" class="react-chip ${rx.mine.has('agree') ? 'on' : ''}" data-react-key="${esc(m.key)}" data-react-kind="agree">${icoSvg('check', 11)} 동의 ${rx.agree}</button>` : ''}
                        ${rx.review > 0 ? `<button type="button" class="react-chip ${rx.mine.has('review') ? 'on' : ''}" data-react-key="${esc(m.key)}" data-react-kind="review">${icoSvg('eye', 11)} 검토중 ${rx.review}</button>` : ''}
                        ${rx.risk > 0 ? `<button type="button" class="react-chip ${rx.mine.has('risk') ? 'on' : ''}" data-react-key="${esc(m.key)}" data-react-kind="risk">${icoSvg('alert', 11)} 위험 ${rx.risk}</button>` : ''}
                        <button type="button" class="react-add-btn" data-react-add="${esc(m.key)}" aria-label="반응 추가" title="반응 추가">+</button>
                        ${state.reactPickerFor === m.key ? `
                          <span class="react-inline-picker" role="group" aria-label="반응 선택">
                            <button type="button" class="react-pick-btn" data-react-pick="agree" data-react-key="${esc(m.key)}">${icoSvg('check', 11)} 동의</button>
                            <button type="button" class="react-pick-btn" data-react-pick="review" data-react-key="${esc(m.key)}">${icoSvg('eye', 11)} 검토중</button>
                            <button type="button" class="react-pick-btn" data-react-pick="risk" data-react-key="${esc(m.key)}">${icoSvg('alert', 11)} 위험</button>
                          </span>
                        ` : ''}
                      </div>
                    </div>
                  </article>
                `;
              }).join('') || '<div class="muted" style="padding:20px;text-align:center">선택한 필터에 해당하는 메시지가 없습니다.</div>'}

              ${renderThreadInteractionsHtml(detail)}

              ${showDecisionCard ? renderInlineDecisionBriefHtml(thrObj, approvalGate, linkedTask, linkedArea, visibleMsgs) : ''}
            </div>

            <div class="room-composer-wrap">
              <div class="turn-retry-banner trb-room" id="roomTurnRetryBanner" role="alert" ${(() => {
                const ft = state.failedRoomTurns && state.failedRoomTurns[thrObj.thread_id];
                return ft ? '' : 'hidden';
              })()}>
                <span class="trb-ico" aria-hidden="true">⚠</span>
                <div class="trb-body">
                  <div class="trb-title">마지막 메시지 전송 실패 — 초안이 보존되어 있습니다</div>
                  <div class="trb-detail" id="roomTurnRetryDetail">${(() => {
                    const ft = state.failedRoomTurns && state.failedRoomTurns[thrObj.thread_id];
                    return ft ? `오류: ${esc(ft.error || '네트워크 오류')} · 보존된 초안: <code>${esc(truncText(ft.body, 64))}</code>` : '';
                  })()}</div>
                </div>
                <div class="trb-acts">
                  <button type="button" class="btn sm primary" id="btnRetryRoomTurn" title="보존된 초록을 그대로 다시 전송합니다">다시 전송 (Resend)</button>
                  <button type="button" class="btn sm trb-discard" id="btnDiscardRoomTurn" title="보존된 실패 초안을 삭제합니다">폐기</button>
                </div>
              </div>
              <div class="room-composer">
                <div class="mention-pop" id="mentionAutoPop" hidden role="listbox" aria-label="멘션 자동완성"></div>
                <div class="composer-mentions">
                  ${mentionAreas.map(a => `<button type="button" class="mention-chip-btn" data-insert-mention="@${esc(a)}">@${esc(a)}</button>`).join('')}
                </div>
                <div class="composer-row">
                  <textarea id="roomMsgInput" rows="1" placeholder="${isMobileViewport() ? '메시지 입력... (@로 멘션)' : `Message #${esc(thrObj.area_name || thrObj.area_id || 'channel')}... (R 포커스 · @ 자동완성 · ⌘/Ctrl+Enter 전송)`}"></textarea>
                  <button type="button" class="btn sm primary" id="btnRoomSend">전송</button>
                </div>
                <div class="composer-foot">
                  <span class="composer-hint mob-hide-kbd">@ 멘션 자동완성 · Enter / ⌘+Enter 전송 · P 핀</span>
                  <label class="wake-chk" for="chkRoomWakeAgent" title="유휴 중인 마지막 응답 에이전트를 깨워 즉시 반응을 받습니다"><input type="checkbox" id="chkRoomWakeAgent" ${state.roomNotifyWake !== false ? 'checked' : ''}><span>에이전트 깨우기</span></label>${showDecisionCard ? '' : '<button type="button" class="btn xs emerald" id="btnRoomAdrQuick">결정 확정</button>'}
                </div>
                ${state.adrDrawerOpen ? `
                  <div class="adr-inline-panel" id="adrInlinePanel">
                    <div style="display:flex;justify-content:space-between;align-items:center;font:700 11px var(--sans);color:var(--emerald-dark)">
                      <span>결론 확정 및 공유</span>
                      <button type="button" class="btn xs ghost" id="btnCloseAdrInline">✕</button>
                    </div>
                    <textarea id="roomAdrInput" rows="2" placeholder="합의된 결론을 입력하세요...">${esc(thrObj.resolution || '')}</textarea>
                    <div style="display:flex;align-items:center;justify-content:space-between;gap:8px">
                      <label style="font-size:11px;display:flex;align-items:center;gap:5px"><input type="checkbox" id="roomAdrFollowup"> 후속 할일 자동 생성</label>
                      <button type="button" class="btn xs emerald" id="btnRoomAdrSubmit">결정 확정 · 공유</button>
                    </div>
                  </div>
                ` : ''}
              </div>
            </div>
          ` : `
            <div style="display:grid;place-items:center;height:100%;padding:24px;text-align:center">
              ${renderEmptyCoachingBox({
                title: '열린 논의 채널이 없습니다',
                hint: 'DB·보안·배포 같은 승인 필수 변경이나 설계 합의가 필요할 때 새 안건 채널을 열어 결정을 확정하세요.',
                ctaId: 'btnEmptyNewChannel',
                ctaLabel: '+ 새 안건 채널 열기',
                guideTab: 'glossary'
              })}
            </div>
          `}
        </section>
      </div>
    `;
  }

  function renderThreadsView(el) {
    const prevPane = state._lastMobRoomPane || 'list';
    const isRoomMode = state.threadViewMode === 'room';
    if (!isRoomMode && state.threadViewMode !== 'inbox') {
      state.threadViewMode = 'inbox';
    }
    const curPane = (isMobileViewport() && isRoomMode) ? (state.mobRoomPane || 'list') : 'list';
    const enteringDetail = curPane === 'detail' && prevPane !== 'detail';
    const leavingDetail = curPane === 'list' && prevPane === 'detail';
    if (enteringDetail && el) {
      state._mobRoomListScrollY = el.scrollTop;
    }
    state._lastMobRoomPane = curPane;
    const scrollOpts = enteringDetail
      ? { resetTop: true }
      : (leavingDetail && typeof state._mobRoomListScrollY === 'number'
        ? { restoreY: state._mobRoomListScrollY }
        : {});
    renderPreservingScroll(el, () => {
    const homeModel = (typeof buildCurrentHomeModel === 'function')
      ? buildCurrentHomeModel(Date.now())
      : { inboxItems: [], actionableInboxItems: [], waitingOnOthersItems: [], snoozedInboxItems: [], kpiMap: { inboxCount: 0 }, inboxHasData: false };
    const allInboxItems = Array.isArray(homeModel.inboxItems) ? homeModel.inboxItems : [];
    const snoozedMap = loadInboxSnoozedLocal();
    const actionableItems = Array.isArray(homeModel.actionableInboxItems)
      ? homeModel.actionableInboxItems
      : allInboxItems.filter(it => !it.waitingOnOthers && !snoozedMap[it.key]);
    const waitingItems = Array.isArray(homeModel.waitingOnOthersItems)
      ? homeModel.waitingOnOthersItems
      : allInboxItems.filter(it => it.waitingOnOthers && !snoozedMap[it.key]);
    const snoozedItems = Array.isArray(homeModel.snoozedInboxItems)
      ? homeModel.snoozedInboxItems
      : allInboxItems.filter(it => Boolean(snoozedMap[it.key]));
    const inboxCount = actionableItems.length;
    syncInboxActionableBadges(inboxCount);
    if (el) el.classList.toggle('mob-in-room-detail', curPane === 'detail');

    const waitingFoldHtml = waitingItems.length > 0
      ? `<details class="hm-waiting-fold" style="margin-top:12px;border-top:1px solid var(--border);padding-top:10px">
          <summary data-noref="section-count" style="cursor:pointer;font-size:12.5px;color:var(--soft);font-weight:600;padding:4px 2px">다른 사람 기다림 ${waitingItems.length}</summary>
          <div style="margin-top:6px">
            ${renderDecisionInboxListHtml(waitingItems, { id: 'decisionWaitingList', isWaiting: true })}
          </div>
        </details>`
      : '';

    const snoozedFoldHtml = (snoozedItems.length > 0 && actionableItems.length > 0)
      ? `<details class="hm-snoozed-fold" style="margin-top:8px;padding-top:8px;border-top:1px solid var(--border)">
          <summary data-noref="section-count" style="cursor:pointer;font-size:12px;color:var(--soft);padding:4px 2px">나중에 볼 일 ${snoozedItems.length}</summary>
          <div style="margin-top:6px">
            ${renderDecisionInboxListHtml(snoozedItems, { id: 'decisionSnoozedList', isSnoozed: true })}
          </div>
        </details>`
      : '';

    const bodyHtml = isRoomMode
      ? renderThreadsRoomHtml()
      : (actionableItems.length > 0
        ? `<section class="hm-inbox" aria-label="확인할 일 전체 목록">
            <div class="hm-inbox-head">
              <div class="hm-inbox-head-left">
                <h3 class="hm-inbox-heading">확인할 일</h3>
                <span class="hm-inbox-cnt tabular-nums" data-noref="section-count">${inboxCount}건</span>
              </div>
              <span class="muted" style="font-size:12px">급한 것이 위에 있어요</span>
            </div>
            ${renderDecisionInboxListHtml(actionableItems, { id: 'decisionInboxList' })}
            ${waitingFoldHtml}
            ${snoozedFoldHtml}
          </section>`
        : `<section class="hm-inbox" aria-label="확인할 일">
            <div class="hm-inbox-empty" style="text-align:center;padding:28px 16px;display:flex;flex-direction:column;align-items:center;gap:10px">
              <p style="margin:0;font-size:15px;font-weight:700;color:var(--text)">모두 봤어요</p>
              <span class="muted" style="font-size:12.5px">${snoozedItems.length > 0 ? `나중에 보기로 미룬 항목이 ${snoozedItems.length}건 있어요.` : '지금 바로 정할 일이 남아 있지 않아요.'}</span>
              <div style="display:flex;gap:8px;flex-wrap:wrap;justify-content:center">
                ${snoozedItems.length > 0 ? `<button type="button" class="btn sm" id="btnToggleSnoozedInbox" aria-expanded="${state._showSnoozedInbox ? 'true' : 'false'}">${state._showSnoozedInbox ? '나중에 볼 일 숨기기' : `나중에 볼 일 ${snoozedItems.length}개 보기`}</button>` : ''}
                <button type="button" class="btn sm primary" data-thmode="room">대화 보기</button>
              </div>
            </div>
            ${(snoozedItems.length > 0 && state._showSnoozedInbox) ? `<div style="margin-top:8px;border-top:1px solid var(--border);padding-top:8px">${renderDecisionInboxListHtml(snoozedItems, { id: 'decisionSnoozedEmptyList', isSnoozed: true })}</div>` : ''}
            ${waitingFoldHtml}
          </section>`);

    const roomListCnt = (state.threads || []).filter(t => matchSearch(t.thread_id, t.title, t.area_name, t.task_id)).length;

    el.innerHTML = `
      <div class="toolbar threads-toolbar">
        <div class="toolbar-left mob-threads-tools">
          <div class="seg-pill" id="threadModeSwitch" role="tablist" aria-label="결정 화면 보기">
            <button type="button" role="tab" aria-selected="${!isRoomMode ? 'true' : 'false'}" data-thmode="inbox" class="${!isRoomMode ? 'active' : ''}">확인할 일${inboxCount ? ` <span class="mob-seg-cnt tabular-nums">${inboxCount}</span>` : ''}</button>
            <button type="button" role="tab" aria-selected="${isRoomMode ? 'true' : 'false'}" data-thmode="room" class="${isRoomMode ? 'active' : ''}">대화${roomListCnt ? ` <span class="mob-seg-cnt tabular-nums">${roomListCnt}</span>` : ''}</button>
          </div>
          ${isRoomMode ? `<button type="button" class="btn sm mob-thr-bulk-btn ${state.bulkThreadMode ? 'primary' : ''}" id="btnMobThrBulk" aria-pressed="${state.bulkThreadMode ? 'true' : 'false'}" title="여러 결정을 골라 한 번에 지시">${state.bulkThreadMode ? '선택 취소' : '선택'}</button>` : ''}
        </div>
        <div class="toolbar-right"><button class="btn sm primary" id="btnAddThread">+ 새 결정 열기</button></div>
      </div>
      ${bodyHtml}
    `;

    el.querySelectorAll('[data-thmode]').forEach(b => b.addEventListener('click', async () => {
      const nextMode = b.dataset.thmode === 'room' ? 'room' : 'inbox';
      const changed = state.threadViewMode !== nextMode;
      state.threadViewMode = nextMode;
      syncUrlHashState({ mode: 'replace' });
      triggerMobHaptic();
      if (state.threadViewMode === 'room' && state.activeThreadId) {
        await ensureThreadDetail(state.activeThreadId);
      }
      renderThreadsView(el);
      if (changed) el.scrollTop = 0;
    }));
    el.querySelector('#btnMobThrBulk')?.addEventListener('click', e => {
      e.stopPropagation();
      triggerMobHaptic();
      el.querySelector('#btnToggleBulkThreads')?.click();
    });
    el.querySelector('#btnAddThread')?.addEventListener('click', openAddThreadModal);
    el.querySelector('#btnRailNewChannel')?.addEventListener('click', openAddThreadModal);
    el.querySelector('#btnEmptyNewChannel')?.addEventListener('click', openAddThreadModal);

    if (!isRoomMode) {
      bindDecisionInboxEnhancements(el);
      bindUnifiedInboxActions(el, { stayOnInbox: true });
    }

    // 대화(회의실) 이벤트 바인딩
    if (state.threadViewMode === 'room') {
      el.querySelectorAll('[data-room-cat]').forEach(b => b.addEventListener('click', () => {
        state.roomCategory = b.dataset.roomCat;
        syncUrlHashState({ mode: 'replace' });
        renderThreadsView(el);
      }));
      el.querySelector('#roomAreaFilterSel')?.addEventListener('change', e => {
        state.roomAreaFilter = e.target.value || '';
        syncUrlHashState({ mode: 'replace' });
        renderThreadsView(el);
      });
      el.querySelectorAll('[data-room-kind]').forEach(b => b.addEventListener('click', () => {
        state.roomKindFilter = b.dataset.roomKind;
        syncUrlHashState();
        renderThreadsView(el);
      }));
      el.querySelectorAll('[data-tri-pin]').forEach(b => b.addEventListener('click', e => {
        e.stopPropagation();
        const on = saveThreadPin(b.dataset.triPin);
        toast(on ? '스레드를 핀(저장됨)에 고정했습니다.' : '스레드 핀을 해제했습니다.', 'ok');
        renderThreadsView(el);
      }));
      el.querySelectorAll('[data-tri-snooze]').forEach(b => b.addEventListener('click', e => {
        e.stopPropagation();
        const tid = b.dataset.triSnooze;
        const cur = loadThreadTriagePrefs().snoozed[tid];
        if (cur) { saveThreadSnooze(tid, 0); toast('스누즈를 해제했습니다.', 'ok'); }
        else { saveThreadSnooze(tid, 1); toast('1시간 동안 로컬 스누즈 큐로 이동했습니다.', 'ok'); }
        renderThreadsView(el);
      }));
      el.querySelectorAll('[data-md-task]').forEach(b => b.addEventListener('click', async e => {
        e.stopPropagation();
        const t = state.tasks.find(x => x.task_id === b.dataset.mdTask);
        if (t) await openTaskInspector(t);
        else toast(`과제 ${b.dataset.mdTask}를 현재 프로젝트에서 찾을 수 없습니다.`, 'info');
      }));
      el.querySelectorAll('[data-md-area]').forEach(b => b.addEventListener('click', e => {
        e.stopPropagation();
        const a = state.areas.find(x => x.area_id === b.dataset.mdArea);
        if (a) openAreaInspector(a);
      }));
      const openRoomThread = async (tid) => {
        if (!tid) return;
        state.activeThreadId = tid;
        state.adrDrawerOpen = false;
        if (isMobileViewport()) {
          state.mobRoomPane = 'detail';
          MobLayerStack.pushLayer('room-detail', () => {
            state.mobRoomPane = 'list';
            MobLayerStack.popLayer('room-detail');
            if (state.tab === 'threads') renderThreadsView(document.getElementById('mainView'));
          });
          triggerMobHaptic();
          renderThreadsView(el);
          await ensureThreadDetail(tid);
          if (state.tab === 'threads' && state.activeThreadId === tid) renderThreadsView(el);
        } else {
          await ensureThreadDetail(tid);
          await openThreadInspector(tid);
          renderThreadsView(el);
        }
      };
      el.querySelectorAll('.room-sub-row').forEach(row => row.addEventListener('click', e => {
        if (e.target.closest('[data-tri-pin], [data-tri-snooze], .bulk-thr-check')) return;
        const btn = row.querySelector('[data-room-thread]');
        if (btn && !e.target.closest('[data-room-thread]')) openRoomThread(btn.dataset.roomThread);
      }));
      el.querySelectorAll('[data-room-thread]').forEach(b => b.addEventListener('click', () => openRoomThread(b.dataset.roomThread)));

      // ---- BB-07: 다중 스레드 선택 & 일괄 지시 ----
      const updateBulkRailBar = () => {
        const cnt = el.querySelector('#bulkRailCnt');
        if (cnt) cnt.textContent = `${state.bulkThreadIds.size}개 선택`;
        const composeBtn = el.querySelector('#btnBulkCompose');
        if (composeBtn) composeBtn.disabled = state.bulkThreadIds.size === 0;
      };
      el.querySelector('#btnToggleBulkThreads')?.addEventListener('click', e => {
        e.stopPropagation();
        state.bulkThreadMode = !state.bulkThreadMode;
        if (!state.bulkThreadMode) state.bulkThreadIds.clear();
        triggerMobHaptic();
        renderThreadsView(el);
      });
      el.querySelectorAll('[data-bulk-thread]').forEach(inp => inp.addEventListener('change', e => {
        e.stopPropagation();
        const tid = inp.dataset.bulkThread;
        if (inp.checked) state.bulkThreadIds.add(tid);
        else state.bulkThreadIds.delete(tid);
        updateBulkRailBar();
      }));
      el.querySelector('#btnBulkCancel')?.addEventListener('click', () => {
        state.bulkThreadMode = false;
        state.bulkThreadIds.clear();
        triggerMobHaptic();
        renderThreadsView(el);
      });
      el.querySelector('#btnBulkCompose')?.addEventListener('click', () => {
        if (!state.bulkThreadIds.size) return;
        triggerMobHaptic();
        openBulkReplyModal([...state.bulkThreadIds]);
      });

      // ---- BB-07: 마지막 응답 에이전트 깨우기 토글 (기본 ON, pt.threads.wake 저장) ----
      el.querySelector('#chkRoomWakeAgent')?.addEventListener('change', e => {
        state.roomNotifyWake = e.currentTarget.checked;
        try { localStorage.setItem('pt.threads.wake', state.roomNotifyWake ? '1' : '0'); } catch {}
        toast(state.roomNotifyWake ? '에이전트 깨우기 켜짐 — 전송 시 마지막 응답 에이전트를 깨웁니다.' : '에이전트 깨우기 꺼짐 — 유휴 에이전트는 다음 정기 턴까지 대기합니다.', 'info');
      });

      // ---- BB-07: 구조화 질문 카드 (qcard) 선택/자유입력/제출/무시 ----
      const syncQcardGroupVisual = (group, cur) => {
        if (!group) return;
        group.querySelectorAll('.qcard-opt').forEach(ob => {
          const ok = ob.dataset.qOpt;
          const on = cur.opts.has(ok === 'free' ? 'free' : Number(ok));
          ob.classList.toggle('on', on);
          ob.setAttribute('aria-checked', on ? 'true' : 'false');
        });
      };
      el.querySelectorAll('[data-q-opt]').forEach(btn => btn.addEventListener('click', e => {
        if (e.target.closest('.qcard-preview')) return; // 미리보기 토글은 선택 상태 변경 없음
        e.stopPropagation();
        const interId = btn.dataset.qInter;
        const qi = Number(btn.dataset.qIdx);
        const key = qcardSelKey(interId, qi);
        const freeInp = el.querySelector(`.qcard-free-input[data-q-inter="${CSS.escape(interId)}"][data-q-idx="${qi}"]`);
        const cur = state.qcardSel[key] || { opts: new Set(), free: (freeInp?.value) || '' };
        const optKey = btn.dataset.qOpt;
        const multi = Boolean(btn.getAttribute('role') === 'checkbox');
        if (optKey === 'free') {
          if (multi) {
            if (cur.opts.has('free')) cur.opts.delete('free');
            else cur.opts.add('free');
          } else {
            // 라디오: 이미 선택된 항목 재클릭 시에도 유지(라디오 시맨틱), 다른 선택 해제
            cur.opts.clear();
            cur.opts.add('free');
            if (freeInp) setTimeout(() => freeInp.focus(), 0);
          }
        } else {
          const oi = Number(optKey);
          if (multi) { if (cur.opts.has(oi)) cur.opts.delete(oi); else cur.opts.add(oi); }
          else { cur.opts.clear(); cur.opts.add(oi); }
        }
        state.qcardSel[key] = cur;
        // 같은 질문 그룹 내 시각 상태만 DOM 갱신 (전체 재렌더 없이)
        syncQcardGroupVisual(btn.closest('.qcard-opts'), cur);
      }));
      el.querySelectorAll('.qcard-free-input').forEach(inp => inp.addEventListener('input', e => {
        e.stopPropagation();
        const interId = inp.dataset.qInter;
        const qi = Number(inp.dataset.qIdx);
        const key = qcardSelKey(interId, qi);
        const cur = state.qcardSel[key] || { opts: new Set(), free: '' };
        cur.free = inp.value;
        if (inp.value.trim() !== '' && !cur.opts.has('free')) {
          const freeBtn = el.querySelector(`.qcard-opt-free[data-q-inter="${CSS.escape(interId)}"][data-q-idx="${qi}"]`);
          if (freeBtn && freeBtn.getAttribute('role') !== 'checkbox') cur.opts.clear(); // 단일 선택: 입력 시작 시 다른 선택 해제
          cur.opts.add('free');
        }
        state.qcardSel[key] = cur;
        syncQcardGroupVisual(inp.closest('.qcard-opts'), cur);
      }));
      el.querySelectorAll('[data-qcard-submit]').forEach(btn => btn.addEventListener('click', async e => {
        e.stopPropagation();
        const interId = btn.dataset.qcardSubmit;
        const card = el.querySelector(`.qcard[data-qcard="${CSS.escape(interId)}"]`);
        if (!card || !state.activeThreadId) return;
        const inter = ((state.threadDetails[state.activeThreadId] || {}).interactions || []).find(x => x && x.interaction_id === interId);
        const questions = (inter && Array.isArray(inter.payload && inter.payload.questions) ? inter.payload.questions : []).slice(0, 10).filter(Boolean);
        const answers = [];
        for (let qi = 0; qi < questions.length; qi++) {
          const q = questions[qi];
          const cur = state.qcardSel[qcardSelKey(interId, qi)] || { opts: new Set(), free: '' };
          const freeVal = (el.querySelector(`.qcard-free-input[data-q-inter="${CSS.escape(interId)}"][data-q-idx="${qi}"]`)?.value || cur.free || '').trim();
          const optEls = [...(card.querySelectorAll(`.qcard-q[data-qcard-q="${qi}"] .qcard-opt:not(.qcard-opt-free)[data-q-inter="${CSS.escape(interId)}"][data-q-idx="${qi}"]`) || [])];
          const checkedEls = optEls.filter(ob => ob.getAttribute('aria-checked') === 'true');
          const selected = checkedEls.map(ob => String(ob.dataset.qVal || '').trim()).filter(Boolean);
          const selectedLabels = checkedEls.map(ob => String(ob.querySelector('.qcard-opt-label')?.textContent || '').trim()).filter(Boolean);
          if (!selected.length && !freeVal) {
            toast(`Q${qi + 1}: 항목을 선택하거나 직접 입력해주세요. (공백만 입력은 제출되지 않습니다)`, 'err');
            return;
          }
          answers.push({
            question_id: String((q && q.id) || `q${qi + 1}`),
            question_index: qi,
            header: String((q && q.header) || ''),
            selected,
            selected_labels: selectedLabels,
            other_text: freeVal
          });
        }
        const orig = btn.textContent;
        btn.disabled = true;
        btn.textContent = '제출 중...';
        try {
          await api(`/api/interactions/${encodeURIComponent(interId)}/answer`, {
            method: 'POST',
            body: JSON.stringify({ answered_by: 'human', answers, notify_last_agent: state.roomNotifyWake !== false })
          });
          Object.keys(state.qcardSel).forEach(k => { if (k.startsWith(`${interId}::`)) delete state.qcardSel[k]; });
          await ensureThreadDetail(state.activeThreadId, true);
          toast('질문 카드 응답이 제출되었습니다.', 'ok');
          await refreshAll();
        } catch (err) {
          toast(err.message, 'err');
        } finally {
          btn.disabled = false;
          btn.textContent = orig;
        }
      }));
      el.querySelectorAll('[data-qcard-dismiss]').forEach(btn => btn.addEventListener('click', async e => {
        e.stopPropagation();
        const interId = btn.dataset.qcardDismiss;
        if (!interId || !state.activeThreadId) return;
        btn.disabled = true;
        try {
          await api(`/api/interactions/${encodeURIComponent(interId)}/dismiss`, { method: 'POST', body: JSON.stringify({}) });
          Object.keys(state.qcardSel).forEach(k => { if (k.startsWith(`${interId}::`)) delete state.qcardSel[k]; });
          await ensureThreadDetail(state.activeThreadId, true);
          toast('질문 카드를 무시했습니다.', 'info');
          await refreshAll();
        } catch (err) {
          toast(err.message, 'err');
          btn.disabled = false;
        }
      }));
      el.querySelectorAll('[data-mob-copy-code]').forEach(b => b.addEventListener('click', async e => {
        e.stopPropagation();
        const txt = b.dataset.mobCopyCode || '';
        try {
          await navigator.clipboard.writeText(txt);
          const orig = b.textContent;
          b.textContent = '✓ 복사됨';
          setTimeout(() => { if (b.isConnected) b.textContent = orig; }, 1400);
          toast('코드 블록이 복사되었습니다.', 'ok');
        } catch { toast('복사할 수 없습니다.', 'info'); }
      }));
      el.querySelector('#btnMobRoomBack')?.addEventListener('click', () => {
        state.mobRoomPane = 'list';
        MobLayerStack.popLayer('room-detail');
        triggerMobHaptic();
        renderThreadsView(el);
      });
      el.querySelector('#btnMobAdrApprove')?.addEventListener('click', async e => {
        const inlineBtn = el.querySelector('#btnInlineApprove');
        if (inlineBtn) { inlineBtn.click(); return; }
        const tid = e.currentTarget.dataset.mobAdrTid;
        if (!tid) return;
        try {
          await resolveThreadWithFeedback(tid, {
            resolution: '모바일 대표(PM) 승인 확정',
            decided_by: 'human',
          });
          await ensureThreadDetail(tid, true);
          await refreshAll();
        } catch (err) { toast(err.message, 'err'); }
      });
      el.querySelector('#btnMobAdrHold')?.addEventListener('click', e => {
        const tid = e.currentTarget.dataset.mobAdrTid;
        if (!tid) return;
        saveThreadSnooze(tid, 1);
        toast('1시간 보류(스누즈) 처리되었습니다.', 'ok');
        state.mobRoomPane = 'list';
        MobLayerStack.popLayer('room-detail');
        renderThreadsView(el);
      });
      el.querySelector('#btnMobAdrResolve')?.addEventListener('click', () => {
        state.adrDrawerOpen = true;
        renderThreadsView(el);
        requestAnimationFrame(() => el.querySelector('#roomAdrInput')?.focus());
      });
      el.querySelectorAll('[data-room-peer]').forEach(b => b.addEventListener('click', () => {
        const pid = b.dataset.roomPeer;
        state.roomPeerFilter = state.roomPeerFilter === pid ? '' : pid;
        renderThreadsView(el);
      }));
      el.querySelector('#btnClearPeerFilter')?.addEventListener('click', () => {
        state.roomPeerFilter = '';
        renderThreadsView(el);
      });
      const toggleReaction = (key, kind) => {
        if (!key || !kind) return;
        const rx = getReactions(key);
        if (rx.mine.has(kind)) { rx.mine.delete(kind); rx[kind] = Math.max(0, rx[kind] - 1); }
        else { rx.mine.add(kind); rx[kind] += 1; }
        state.reactPickerFor = '';
        renderThreadsView(el);
      };
      el.querySelectorAll('[data-react-kind]').forEach(b => b.addEventListener('click', e => {
        e.stopPropagation();
        toggleReaction(b.dataset.reactKey, b.dataset.reactKind);
      }));
      el.querySelectorAll('[data-react-add]').forEach(b => b.addEventListener('click', e => {
        e.stopPropagation();
        state.reactPickerFor = state.reactPickerFor === b.dataset.reactAdd ? '' : b.dataset.reactAdd;
        renderThreadsView(el);
      }));
      el.querySelectorAll('[data-react-pick]').forEach(b => b.addEventListener('click', e => {
        e.stopPropagation();
        toggleReaction(b.dataset.reactKey, b.dataset.reactPick);
      }));
      el.querySelectorAll('[data-toggle-thread-logs]').forEach(b => b.addEventListener('click', e => {
        e.stopPropagation();
        state.threadShowLogs = !state.threadShowLogs;
        renderThreadsView(el);
      }));
      el.querySelectorAll('[data-tldr-task]').forEach(b => b.addEventListener('click', async e => {
        e.stopPropagation();
        const t = state.tasks.find(x => x.task_id === b.dataset.tldrTask);
        if (t) await openTaskInspector(t);
      }));
      el.querySelectorAll('[data-tldr-new-task]').forEach(b => b.addEventListener('click', e => {
        e.stopPropagation();
        openAddTaskModal();
      }));
      el.querySelectorAll('[data-insert-mention]').forEach(b => b.addEventListener('click', () => {
        const inp = el.querySelector('#roomMsgInput');
        if (!inp) return;
        const tok = b.dataset.insertMention;
        inp.value = `${inp.value}${inp.value && !inp.value.endsWith(' ') ? ' ' : ''}${tok} `;
        inp.focus();
      }));

      const sendRoomComment = async (retryDraft = null) => {
        const inp = el.querySelector('#roomMsgInput');
        const isRetry = Boolean(retryDraft);
        const body = isRetry ? String(retryDraft.body || '').trim() : (inp ? inp.value : '').trim();
        if (!body || !state.activeThreadId) return;
        const mentions = isRetry
          ? (Array.isArray(retryDraft.mentions) ? retryDraft.mentions : [])
          : [...new Set((body.match(/@([a-zA-Z0-9가-힣_-]+)/g) || []).map(s => s.slice(1)))];
        try {
          // BB-07: 마지막 응답 에이전트 깨우기(#chkRoomWakeAgent) — 기본 ON
          const res = await api(`/api/threads/${encodeURIComponent(state.activeThreadId)}/comments`, {
            method: 'POST',
            body: JSON.stringify({ author: 'human', body, mentions, notify_last_agent: state.roomNotifyWake !== false })
          });
          if (!isRetry && inp) inp.value = '';
          if (state.failedRoomTurns) delete state.failedRoomTurns[state.activeThreadId]; // BB-11: 복구 성공 시 배너 해제
          await ensureThreadDetail(state.activeThreadId, true);
          if (res && res.woken_peer) toast(`메시지 전송 · @${res.woken_peer} 깨움`, 'ok');
          else if (isRetry) toast('실패했던 메시지를 다시 전송했습니다.', 'ok');
          else toast('메시지가 채널에 전송되었습니다.', 'ok');
          await refreshAll();
        } catch (err) {
          // BB-11: 실패 턴 보존 — 초안·멘션·오류를 저장하고 컴포저 위 재시도 배너 노출
          if (!state.failedRoomTurns) state.failedRoomTurns = {};
          state.failedRoomTurns[state.activeThreadId] = { body, mentions, error: err.message, at: Date.now() };
          toast(`전송 실패 — 메시지가 보존되었습니다: ${err.message}`, 'err');
          renderThreadsView(el);
        }
      };

      el.querySelector('#btnRoomSend')?.addEventListener('click', () => sendRoomComment());

      // ---- BB-11: 실패 턴 재시도 배너 (다시 전송 · 폐기) ----
      el.querySelector('#btnRetryRoomTurn')?.addEventListener('click', async () => {
        const ft = state.failedRoomTurns && state.failedRoomTurns[state.activeThreadId];
        if (!ft) return;
        const btn = el.querySelector('#btnRetryRoomTurn');
        if (btn) btn.disabled = true;
        try {
          await sendRoomComment({ body: ft.body, mentions: ft.mentions });
        } finally {
          if (btn && btn.isConnected) btn.disabled = false;
        }
      });
      el.querySelector('#btnDiscardRoomTurn')?.addEventListener('click', () => {
        if (state.failedRoomTurns) delete state.failedRoomTurns[state.activeThreadId];
        toast('실패한 메시지 초안을 폐기했습니다.', 'info');
        renderThreadsView(el);
      });
      const roomInp = el.querySelector('#roomMsgInput');
      const mentionPop = el.querySelector('#mentionAutoPop');
      const mentionPool = [...new Set([
        ...state.areas.map(a => a.name).filter(Boolean),
        ...allPeerMembers().map(p => p.peer_id).filter(Boolean),
      ])];
      if (roomInp) {
        roomInp.addEventListener('input', () => {
          roomInp.style.height = 'auto';
          roomInp.style.height = `${Math.min(120, Math.max(32, roomInp.scrollHeight))}px`;
          if (!mentionPop) return;
          const m = roomInp.value.slice(0, roomInp.selectionStart).match(/@([a-zA-Z0-9_가-힣.-]*)$/);
          if (!m) { mentionPop.hidden = true; return; }
          const q = m[1].toLowerCase();
          const hits = mentionPool.filter(x => x.toLowerCase().includes(q)).slice(0, 6);
          if (!hits.length) { mentionPop.hidden = true; return; }
          mentionPop.innerHTML = hits.map((h, i) => `<button type="button" class="${i === 0 ? 'active' : ''}" data-m-pick="${esc(h)}">@${esc(h)}</button>`).join('');
          mentionPop.hidden = false;
          mentionPop.querySelectorAll('[data-m-pick]').forEach(btn => btn.addEventListener('click', () => {
            const pos = roomInp.selectionStart;
            const before = roomInp.value.slice(0, pos).replace(/@[a-zA-Z0-9_가-힣.-]*$/, `@${btn.dataset.mPick} `);
            roomInp.value = before + roomInp.value.slice(pos);
            mentionPop.hidden = true;
            roomInp.focus();
          }));
        });
        roomInp.addEventListener('keydown', e => {
          if (isImeComposing(e)) return;
          if ((e.metaKey || e.ctrlKey) && e.key === 'Enter') {
            e.preventDefault();
            sendRoomComment();
            return;
          }
          if (e.key === 'Enter' && !e.shiftKey) {
            if (mentionPop && !mentionPop.hidden) {
              const act = mentionPop.querySelector('button.active');
              if (act) { e.preventDefault(); act.click(); return; }
            }
            e.preventDefault();
            sendRoomComment();
          } else if (e.key === 'Escape' && mentionPop && !mentionPop.hidden) {
            e.preventDefault();
            mentionPop.hidden = true;
          }
        });
      }

      const toggleAdr = () => { state.adrDrawerOpen = !state.adrDrawerOpen; renderThreadsView(el); };
      el.querySelector('#btnToggleAdrDrawer')?.addEventListener('click', toggleAdr);
      el.querySelector('#btnRoomAdrQuick')?.addEventListener('click', toggleAdr);
      el.querySelector('#btnCloseAdrInline')?.addEventListener('click', () => { state.adrDrawerOpen = false; renderThreadsView(el); });
      el.querySelector('#btnRoomAdrSubmit')?.addEventListener('click', async () => {
        const resTxt = el.querySelector('#roomAdrInput')?.value.trim();
        if (!resTxt) return toast('결정 결론 내용을 입력하세요.', 'err');
        const followup = Boolean(el.querySelector('#roomAdrFollowup')?.checked);
        const thr = state.threads.find(x => x.thread_id === state.activeThreadId);
        try {
          await resolveThreadWithFeedback(state.activeThreadId, {
            resolution: resTxt,
            decided_by: 'human',
            create_followup_task: followup,
            followup_title: thr ? `[후속] ${thr.title}` : '[후속] 결정 실행',
            followup_area_id: thr?.area_id || undefined,
          });
          state.adrDrawerOpen = false;
          await ensureThreadDetail(state.activeThreadId, true);
          await refreshAll();
        } catch (err) { toast(err.message, 'err'); }
      });

      // 인라인 Waiting for you 승인/반려 카드 핸들러
      el.querySelector('#btnWaitSwitchHuman')?.addEventListener('click', async () => {
        const tid = state.activeThreadId;
        if (!tid) return toast('전환할 안건이 선택되지 않았습니다.', 'err');
        try {
          await api(`/api/threads/${encodeURIComponent(tid)}`, {
            method: 'PATCH',
            body: JSON.stringify({ status: 'needs_human', waiting_on: 'human' })
          });
          toast('대표 결정 필요 상태로 전환했습니다.', 'ok');
          await ensureThreadDetail(tid, true);
          await refreshAll();
        } catch (err) { toast(err.message, 'err'); }
      });
      el.querySelector('#btnInlineApprove')?.addEventListener('click', async e => {
        const kind = e.currentTarget.dataset.gateKind;
        const target = e.currentTarget.dataset.gateTarget;
        if (e.currentTarget.dataset.openAdr === '1') {
          state.adrDrawerOpen = true;
          renderThreadsView(el);
          requestAnimationFrame(() => el.querySelector('#roomAdrInput')?.focus());
          return;
        }
        try {
          if (kind === 'area_approval') {
            await api(`/api/areas/${encodeURIComponent(target)}/approve`, { method: 'POST', body: JSON.stringify({ approved_by: 'human' }) });
            clearRejectedAreaLocal(target);
            const unassigned = (state.tasks || []).filter(t => t && t.area_id === target && !t.assignee_id && !t.assignee_person_id && t.status !== 'done' && t.status !== 'cancelled');
            if (unassigned.length > 0) {
              toast(`승인했어요 · 할일 담당자가 아직 없어요 (${unassigned.length}건)`, 'ok', {
                label: '맡기기',
                onClick: async () => { await openTaskInspector(unassigned[0], { fromTab: 'threads', keepTab: true }); },
              });
            } else {
              toast('영역을 승인했어요 · 작업을 이어갈 수 있어요.', 'ok');
            }
          } else if (kind === 'blocked_task' && typeof openUnblockModal === 'function') {
            const bt = (state.tasks || []).find(x => x && x.task_id === target) || { task_id: target };
            openUnblockModal(bt, {
              onDone: async () => { await ensureThreadDetail(state.activeThreadId, true); }
            });
            return;
          } else if (kind === 'merge_pr' || kind === 'blocked_task') {
            const nextSt = kind === 'merge_pr' ? 'done' : 'running';
            const r = await api(`/api/tasks/${encodeURIComponent(target)}/transition`, { method: 'POST', body: JSON.stringify({ status: nextSt, actor: 'human' }) });
            const tk = (state.tasks || []).find(x => x && x.task_id === target);
            const lbl = truncText((tk && tk.title) || '할일', 20);
            toast(nextSt === 'done' ? `승인했어요 · '${lbl}' 완료로 옮겼어요` : `막힘을 풀었어요 · '${lbl}' 다시 움직여요`, 'ok', undoToastAction(r?._undoEntryId));
          } else if (kind === 'task_proposal') {
            await api(`/api/tasks/${encodeURIComponent(target)}/approve-proposal`, { method: 'POST', body: JSON.stringify({}) });
            const tk = (state.tasks || []).find(x => x && x.task_id === target);
            if (tk && !tk.assignee_id && !tk.assignee_person_id) {
              toast('제안을 받았어요 · 할일 담당자가 아직 없어요', 'ok', {
                label: '맡기기',
                onClick: async () => { await openTaskInspector(tk, { fromTab: 'threads', keepTab: true }); },
              });
            } else {
              toast('제안을 받았어요 · 진행 목록에 올렸어요.', 'ok');
            }
          } else if (kind === 'member_check') {
            if (e.currentTarget.dataset.meDone === '1') {
              const btnEl = e.currentTarget;
              const doApprove = async () => {
                await api(`/api/tasks/${encodeURIComponent(target)}/member-check/approve`, {
                  method: 'POST',
                  body: JSON.stringify({})
                });
                const tk = (state.tasks || []).find(x => x && x.task_id === target);
                toast(`확인했어요 · '${truncText((tk && tk.title) || '할일', 20)}' 완료로 옮겼어요`, 'ok', {
                  label: '되돌리기',
                  onClick: async () => {
                    try {
                      await api(`/api/tasks/${encodeURIComponent(target)}/transition`, {
                        method: 'POST',
                        body: JSON.stringify({ status: 'verifying', actor: 'human' }),
                      });
                      toast('완료 처리를 되돌렸어요.', 'info');
                      await refreshAll();
                    } catch (e2) { toast((e2 && e2.message) || '되돌리지 못했어요.', 'err'); }
                  },
                });
              };
              if (typeof runWithSubmitGuard === 'function') await runWithSubmitGuard(btnEl, doApprove, { busyLabel: '처리하는 중…' });
              else await doApprove();
            } else {
              toast('검증 확인을 위해 과제 상세를 엽니다. 주인 컴퓨터에서 증거를 확인해 주세요.', 'info');
              await ensureThreadDetail(state.activeThreadId, true);
              await refreshAll();
              const mt = (state.tasks || []).find(x => x.task_id === target);
              if (mt) await openTaskInspector(mt);
              return;
            }
          } else if (kind === 'thread_resolve') {
            const selectedOpt = el.querySelector('#inlineWaitCard input[name="dbriefOpt"]:checked');
            const choiceLbl = selectedOpt ? (selectedOpt.dataset.optLabel || selectedOpt.value) : '';
            const payload = selectedOpt
              ? {
                  selected_option_id: selectedOpt.value,
                  selected_option_label: selectedOpt.dataset.optLabel || '',
                  resolution: `[선택 확정] ${selectedOpt.dataset.optLabel || selectedOpt.value}`,
                  decided_by: 'human'
                }
              : { resolution: '대표(PM) 인라인 승인 확정 — 제안안대로 진행', decided_by: 'human' };
            await resolveThreadWithFeedback(target, payload, choiceLbl);
          }
          await ensureThreadDetail(state.activeThreadId, true);
          await refreshAll();
        } catch (err) { toast(err.message, 'err'); }
      });

      el.querySelector('#btnRequestDecisionBrief')?.addEventListener('click', async (event) => {
        const tid = state.activeThreadId;
        if (!tid) return toast('요청할 안건이 선택되지 않았습니다.', 'err');
        if (!state.briefReqInFlight) state.briefReqInFlight = new Set();
        if (state.briefReqInFlight.has(tid)) return;
        const formatPeerLabel = (peerId) => {
          const m = allPeerMembers().find(x => x && x.peer_id === peerId);
          return m && m.display_name ? `${m.display_name} (${peerId})` : peerId;
        };
        const btn = event.currentTarget;
        let completed = false;
        state.briefReqInFlight.add(tid);
        btn.disabled = true;
        btn.textContent = '요청 전송 중...';
        try {
          const res = await api(`/api/threads/${encodeURIComponent(tid)}/comments`, {
            method: 'POST',
            body: JSON.stringify({
              author: 'human',
              body: '[결단 브리프 요청] 무엇을 결정해야 하는지 핵심 질문 1줄, 선택지(추천안 포함), 승인/반려 시 실행 결과를 정리해 update_decision으로 등록해 주세요.',
              mentions: [],
              notify_last_agent: true
            })
          });
          await ensureThreadDetail(tid, true);
          if (res && res.woken_peer) {
            toast(`결단 브리프 정리를 ${formatPeerLabel(res.woken_peer)}에게 전송했습니다.`, 'ok');
          } else if (res && res.wake_attempted_peer) {
            toast(`댓글은 등록됐으나 에이전트(${formatPeerLabel(res.wake_attempted_peer)}) 깨우기에 실패했습니다. 접속 상태를 확인하거나 직접 @멘션해 주세요.`, 'err');
          } else {
            toast('댓글은 등록됐으나 연결된 에이전트를 찾지 못했습니다. 담당 봇을 배정하거나 @멘션해 주세요.', 'err');
          }
          completed = true;
        } catch (err) { toast(err.message, 'err'); }
        finally {
          try {
            if (completed) await refreshAll();
          } finally {
            state.briefReqInFlight.delete(tid);
            const liveBtn = el.querySelector('#btnRequestDecisionBrief');
            if (liveBtn && state.activeThreadId === tid) {
              liveBtn.disabled = false;
              liveBtn.textContent = '에이전트에 정리 요청';
            }
          }
        }
      });
      el.querySelector('#btnMarkExternalWait')?.addEventListener('click', async () => {
        const tid = state.activeThreadId;
        if (!tid) return toast('전환할 안건이 선택되지 않았습니다.', 'err');
        try {
          await api(`/api/threads/${encodeURIComponent(tid)}`, {
            method: 'PATCH',
            body: JSON.stringify({ status: 'open', waiting_on: 'external', waiting_reason: '외부 응답·승인 대기 중' })
          });
          await ensureThreadDetail(tid, true);
          toast('외부 대기 상태로 전환했습니다.', 'ok');
          await refreshAll();
        } catch (err) { toast(err.message, 'err'); }
      });
      el.querySelector('#btnInlineSnooze')?.addEventListener('click', () => {
        const tid = state.activeThreadId;
        if (!tid) return toast('보류할 안건이 선택되지 않았습니다.', 'err');
        saveThreadSnooze(tid, 1);
        toast('1시간 보류(스누즈) 처리되었습니다.', 'ok');
        renderThreadsView(el);
      });

      el.querySelector('#btnInlineRejectToggle')?.addEventListener('click', () => {
        const box = el.querySelector('#inlineRejectBox');
        if (box) { box.hidden = !box.hidden; if (!box.hidden) el.querySelector('#inlineRejectInput')?.focus(); }
      });
      el.querySelector('#inlineRejectInput')?.addEventListener('keydown', ev => {
        const ime = (typeof isImeComposing === 'function') ? isImeComposing(ev) : Boolean(ev && (ev.isComposing || ev.keyCode === 229 || ev.which === 229));
        if (ime) return;
        if (ev.key === 'Enter') {
          ev.preventDefault();
          el.querySelector('#btnInlineRejectSubmit')?.click();
        } else if (ev.key === 'Escape') {
          ev.preventDefault();
          const box = el.querySelector('#inlineRejectBox');
          if (box) box.hidden = true;
        }
      });
      el.querySelector('#btnInlineRejectSubmit')?.addEventListener('click', async e => {
        const reason = el.querySelector('#inlineRejectInput')?.value.trim() || '';
        const kind = e.currentTarget.dataset.gateKind;
        const target = e.currentTarget.dataset.gateTarget;
        const isProposalGate = kind === 'task_proposal' || kind === 'area_approval';
        if (!isProposalGate && !reason) return toast('반려 사유를 입력하세요.', 'err');
        try {
          if (kind === 'task_proposal') {
            await rejectTaskProposal(target, reason);
            await ensureThreadDetail(state.activeThreadId, true);
            return;
          }
          if (kind === 'area_approval') {
            await rejectAreaProposal(target, reason);
            await ensureThreadDetail(state.activeThreadId, true);
            return;
          }
          if (state.activeThreadId) {
            await api(`/api/threads/${encodeURIComponent(state.activeThreadId)}/comments`, {
              method: 'POST',
              body: JSON.stringify({ author: 'human', body: `[반려] ${reason}`, mentions: [] })
            });
          }
          let transitionUndoId = null;
          if (kind === 'merge_pr' || kind === 'blocked_task') {
            const r = await api(`/api/tasks/${encodeURIComponent(target)}/transition`, {
              method: 'POST',
              body: JSON.stringify({ status: 'blocked', close_reason: reason, actor: 'human' })
            });
            transitionUndoId = r?._undoEntryId;
          }
          await ensureThreadDetail(state.activeThreadId, true);
          toast('반려 사유가 기록되었습니다.', 'ok', undoToastAction(transitionUndoId));
          await refreshAll();
        } catch (err) { toast(err.message, 'err'); }
      });

      const streamEl = el.querySelector('#roomStream');
      if (streamEl) {
        // WT-02: 첫 메시지 헤더가 상단 요약 바에 잘리지 않도록 짧은 스레드/초기 브리프는 상단 유지
        const scrollRoom = () => {
          const msgCount = streamEl.querySelectorAll('.msg-row').length;
          const waitCard = streamEl.querySelector('#inlineWaitCard');
          if (waitCard) {
            const waitTopFromStart = waitCard.getBoundingClientRect().top - streamEl.getBoundingClientRect().top + streamEl.scrollTop;
            if (msgCount <= 2 || waitTopFromStart < streamEl.clientHeight * 0.6) {
              streamEl.scrollTop = 0;
            } else {
              streamEl.scrollTop = Math.max(0, waitTopFromStart - 8);
            }
          } else if (streamEl.scrollHeight <= streamEl.clientHeight + 8 || msgCount <= 2) {
            streamEl.scrollTop = 0;
          } else {
            streamEl.scrollTop = streamEl.scrollHeight;
          }
        };
        scrollRoom();
        requestAnimationFrame(scrollRoom);
      }
    }
    }, scrollOpts);
  }

  function buildBridgeMessages() {
    // 실제 기록된 브로커 메시지만 반환 (과제·스레드·마일스톤에서 시그널/전달률 합성 금지)
    return [...(state.bridgeMessages || [])]
      .filter(m => m && (m.id || m.text))
      .sort((a, b) => Number(b.sent_at || 0) - Number(a.sent_at || 0));
  }

  function renderBridgeInspectorSection(filterPeerId = '', pairPeerId = '') {
    const allMsgs = buildBridgeMessages();
    const members = allPeerMembers();
    const peerIds = [...new Set(members.map(m => m.peer_id))];

    const matched = allMsgs.filter(m => {
      if (state.bridgeUndeliveredOnly && m.delivered) return false;
      if (filterPeerId && pairPeerId) {
        return (m.from_id === filterPeerId && m.to_id === pairPeerId) || (m.from_id === pairPeerId && m.to_id === filterPeerId);
      }
      if (filterPeerId) {
        return m.from_id === filterPeerId || m.to_id === filterPeerId;
      }
      return true;
    });

    const routeSpan = id => `<span style="color:var(--text);font-weight:700">${esc(id)}</span>`;

    return `
      <div class="insp-sec">
        <div style="display:flex;align-items:center;justify-content:space-between;gap:6px">
          <h4>에이전트 메시지 송수신 (${matched.length})</h4>
          <label style="font-size:10.5px;display:flex;align-items:center;gap:4px;color:var(--soft);cursor:pointer">
            <input type="checkbox" id="inspBridgeUndelivered" ${state.bridgeUndeliveredOnly ? 'checked' : ''}> 미전달만
          </label>
        </div>
        <div style="display:flex;flex-direction:column;gap:7px;max-height:260px;overflow-y:auto">
          ${matched.slice(0, 18).map(m => `
            <article class="pb-msg-item ${m.delivered ? '' : 'queued'}">
              <div class="pb-msg-route">
                <span>${routeSpan(m.from_id)} → ${routeSpan(m.to_id)}</span>
                <span class="badge ${m.delivered ? 'ok' : 'warn'}">${m.delivered ? '전달됨' : '대기열'}</span>
              </div>
              <div class="pb-msg-body">${highlightMentions(m.text)}</div>
              <div class="pb-msg-foot">
                ${m.tag ? `<span class="badge">${esc(m.tag)}</span>` : ''}
                <time>${esc(fmtTimeAgo(m.sent_at))}</time>
              </div>
            </article>
          `).join('') || '<div class="muted" style="font-size:11px;padding:6px">조건에 맞는 시그널 메시지가 없습니다.</div>'}
        </div>
      </div>

      <div class="insp-sec">
        <h4>직접 메시지 발송 (peers-bridge)</h4>
        <div class="field-grid">
          <div class="f-group full">
            <label>받는 팀원</label>
            <select id="inspBridgeTo">
              ${peerIds.map(pid => {
                const rawLbl = resolvePeerDisplayName(pid);
                const dispLbl = /^mcp-[a-f0-9-]+$/i.test(rawLbl) ? '연결된 에이전트' : rawLbl;
                return `<option value="${esc(pid)}" ${(filterPeerId === pid || pairPeerId === pid) ? 'selected' : ''}>${esc(dispLbl)}</option>`;
              }).join('') || '<option value="">아직 팀원이 없어요</option>'}
            </select>
          </div>
          <div class="f-group full">
            <label>메시지</label>
            <textarea id="inspBridgeText" rows="2" placeholder="예: @api 스키마 변경 확인 후 PR 검증 부탁합니다"></textarea>
          </div>
        </div>
        <button type="button" class="btn sm primary" id="btnInspBridgeSend">전송 (peers-bridge)</button>
      </div>
    `;
  }

  function bindBridgeInspectorEvents(reopenFn) {
    document.getElementById('inspBridgeUndelivered')?.addEventListener('change', e => {
      state.bridgeUndeliveredOnly = e.target.checked;
      reopenFn();
    });
    document.getElementById('btnInspBridgeSend')?.addEventListener('click', () => {
      const toId = document.getElementById('inspBridgeTo')?.value || '';
      if (!toId) return toast('받는 팀원이 없어요.', 'err');
      const txt = document.getElementById('inspBridgeText')?.value.trim();
      if (!txt) return toast('전송할 메시지를 입력하세요.', 'err');
      const tagMatch = txt.match(/(\[(?:task|milestone|PR)[^\]]+\]|@[a-zA-Z0-9가-힣_-]+)/);
      const msg = {
        id: `local:${Date.now()}`,
        from_id: 'human',
        to_id: toId,
        tag: tagMatch ? tagMatch[1] : 'direct',
        text: txt,
        delivered: true,
        sent_at: Date.now()
      };
      state.bridgeMessages.unshift(msg);
      state.feedEvents.unshift({ at: msg.sent_at, kind: 'peers-bridge', msg: `human → ${toId}: ${txt}` });
      toast(`${toId}에게 메시지를 발송했습니다.`, 'ok');
      reopenFn();
      if (state.tab === 'devices') renderDevicesView(document.getElementById('mainView'));
    });
  }
