
  // =========================================================
  // 뷰 ① 목표·일정 — 자유 조정 WBS 트리 + 인터랙티브 간트 차트
  // =========================================================
  function wbsSafeSortOrder(v) {
    if (v === null || v === undefined || v === '') return 0;
    const n = Number(v);
    return Number.isFinite(n) ? Math.trunc(n) : 0;
  }

  function wbsFindMilestoneTitle(milestoneId) {
    const id = String(milestoneId || '').trim();
    if (!id) return '';
    const pools = [
      ...(state.overview?.milestones || []),
      ...(state.wbs?.milestones || []),
      ...(state.milestones || []),
    ];
    const found = pools.find(m => m && String(m.milestone_id || '') === id);
    return found && found.title ? String(found.title) : '';
  }

  function wbsShowQuickAddToast(created, title, assignedMilestoneId) {
    const taskId = created && created.task_id ? String(created.task_id) : '';
    const msId = assignedMilestoneId ? String(assignedMilestoneId).trim() : '';
    const msTitle = msId ? (wbsFindMilestoneTitle(msId) || '선택한 목표') : '';
    const shortTitle = title ? `"${truncText(title, 22)}"` : '새 할일';
    const msg = msId
      ? `‘${msTitle}’에 ${shortTitle} 할일을 추가했어요`
      : `‘목표 없음’에 ${shortTitle} 할일을 추가했어요`;
    if (!taskId) {
      toast(msg, 'ok');
      return;
    }
    toast(msg, 'ok', {
      label: '목표 고르기',
      onClick: async () => {
        try {
          await refreshAll();
          await openRef({ kind: 'task', id: taskId });
          requestAnimationFrame(() => {
            const disc = document.querySelector('#inspBody details.mob-edit-disclosure');
            if (disc) disc.open = true;
            const sel = document.getElementById('itMilestone');
            if (sel) {
              sel.scrollIntoView({ behavior: 'smooth', block: 'center' });
              try { sel.focus(); } catch {}
            }
          });
        } catch (err) { toast(err.message || '상세를 열지 못했어요.', 'err'); }
      }
    });
    const wrap = document.getElementById('toastWrap');
    const toastEl = wrap && wrap.lastElementChild;
    const closeBtn = toastEl && toastEl.querySelector('.toast-x');
    if (toastEl && closeBtn && !toastEl.querySelector('[data-qa-undo]')) {
      const undoBtn = document.createElement('button');
      undoBtn.type = 'button';
      undoBtn.className = 'toast-act';
      undoBtn.dataset.qaUndo = taskId;
      undoBtn.setAttribute('aria-label', '방금 추가한 할일 취소하기');
      undoBtn.textContent = '되돌리기';
      undoBtn.addEventListener('click', async () => {
        undoBtn.disabled = true;
        try {
          await api(`/api/tasks/${encodeURIComponent(taskId)}/transition`, {
            method: 'POST',
            body: JSON.stringify({ status: 'cancelled', actor: 'human', close_reason: '방금 추가 취소' })
          });
          toast('방금 추가한 할일을 취소했어요.', 'ok');
          await refreshAll();
        } catch (err) {
          toast(err.message || '되돌리지 못했어요.', 'err');
        } finally {
          closeBtn.click();
        }
      });
      toastEl.insertBefore(undoBtn, closeBtn);
    }
  }

  async function wbsMoveTaskStep(taskId, dir) {
    const t = findWbsTask(taskId) || (state.tasks || []).find(x => x && x.task_id === taskId);
    if (!t) return;
    const msKey = String(t.milestone_id || '');
    const parentKey = String(t.parent_task_id || '');
    const allTasks = Array.isArray(state.tasks) && state.tasks.length ? state.tasks : [t];
    const siblings = allTasks
      .filter(x => x && String(x.milestone_id || '') === msKey && String(x.parent_task_id || '') === parentKey)
      .slice()
      .sort((a, b) => {
        const sDiff = wbsSafeSortOrder(a.sort_order) - wbsSafeSortOrder(b.sort_order);
        if (sDiff) return sDiff;
        return (Number(a.created_at) || 0) - (Number(b.created_at) || 0);
      });
    const idx = siblings.findIndex(x => x.task_id === taskId);
    if (idx < 0 || siblings.length < 2) {
      const curSort = wbsSafeSortOrder(t.sort_order);
      const nextSort = dir === 'up' ? Math.max(0, curSort - 1) : curSort + 1;
      if (nextSort === curSort) {
        toast('이미 맨 위예요.', 'info');
        return;
      }
      try {
        await api(`/api/tasks/${encodeURIComponent(taskId)}`, { method: 'PATCH', body: JSON.stringify({ sort_order: nextSort }) });
        await refreshAll();
      } catch (err) { toast(err.message, 'err'); }
      return;
    }
    const targetIdx = dir === 'up' ? idx - 1 : idx + 1;
    if (targetIdx < 0 || targetIdx >= siblings.length) {
      toast(dir === 'up' ? '이미 맨 위예요.' : '이미 맨 아래예요.', 'info');
      return;
    }
    const nextOrder = siblings.slice();
    const [moved] = nextOrder.splice(idx, 1);
    nextOrder.splice(targetIdx, 0, moved);
    const hasTies = siblings.some((x, i) => i > 0 && wbsSafeSortOrder(x.sort_order) === wbsSafeSortOrder(siblings[i - 1].sort_order));
    try {
      if (hasTies) {
        for (let i = 0; i < nextOrder.length; i++) {
          const item = nextOrder[i];
          const wanted = i + 1;
          if (wbsSafeSortOrder(item.sort_order) !== wanted) {
            await api(`/api/tasks/${encodeURIComponent(item.task_id)}`, {
              method: 'PATCH',
              body: JSON.stringify({ sort_order: wanted })
            });
          }
        }
      } else {
        const a = siblings[idx];
        const b = siblings[targetIdx];
        const sortA = wbsSafeSortOrder(a.sort_order);
        const sortB = wbsSafeSortOrder(b.sort_order);
        await api(`/api/tasks/${encodeURIComponent(a.task_id)}`, {
          method: 'PATCH',
          body: JSON.stringify({ sort_order: sortB })
        });
        await api(`/api/tasks/${encodeURIComponent(b.task_id)}`, {
          method: 'PATCH',
          body: JSON.stringify({ sort_order: sortA })
        });
      }
      await refreshAll();
    } catch (err) { toast(err.message, 'err'); }
  }

  function openCancelTaskModal(task, opts = {}) {
    if (!task || !task.task_id) return;
    const tid = String(task.task_id);
    const st = String(task.status || '').toLowerCase();
    const isActive = ['running', 'dispatched', 'accepted', 'verifying'].includes(st);
    const reasons = ['중복이에요', '방향이 바뀌었어요', '잘못 만들었어요', '기타'];
    const bodyHtml = `
      <div style="display:flex;flex-direction:column;gap:12px">
        <div style="font-size:13px"><b>${esc(task.title || '할일')}</b>을(를) ‘안 하기로’ 바꿀까요?</div>
        ${isActive ? `<div class="insp-reason-note is-danger" role="alert" style="margin:0">하는 중이에요. 멈추라고 알릴까요? 취소 처리하면 ‘취소됨’으로 옮겨지고 언제든 다시 살릴 수 있어요.</div>` : `<div class="muted" style="font-size:12px">취소된 할일은 진행률에서 빠지며, 상세 화면에서 언제든 ‘다시 살리기’로 되돌릴 수 있어요.</div>`}
        <fieldset style="border:1px solid var(--border);border-radius:8px;padding:10px 12px;margin:0;display:flex;flex-direction:column;gap:8px">
          <legend style="font-size:12px;font-weight:600;padding:0 4px">이유 고르기</legend>
          ${reasons.map((r, i) => `
            <label style="display:flex;align-items:center;gap:8px;font-size:13px;cursor:pointer">
              <input type="radio" name="cancelTaskReason" value="${esc(r)}" ${i === 0 ? 'checked' : ''}>
              <span>${esc(r)}</span>
            </label>
          `).join('')}
        </fieldset>
        <div class="f-group">
          <label class="f-label" for="cancelTaskNote">한 줄 메모 (선택)</label>
          <input id="cancelTaskNote" class="f-input" type="text" placeholder="예: 비슷한 할일로 합쳤어요" autocomplete="off">
        </div>
        <div id="cancelTaskErr" class="pt-inline-err" role="alert" hidden></div>
      </div>
    `;
    openModal(isActive ? '하는 중인 할일 안 하기로' : '할일 안 하기로', bodyHtml, async () => {
      const picked = document.querySelector('input[name="cancelTaskReason"]:checked')?.value || '잘못 만들었어요';
      const note = (document.getElementById('cancelTaskNote')?.value || '').trim();
      const closeReason = note ? `${picked} — ${note}` : picked;
      const errBox = document.getElementById('cancelTaskErr');
      try {
        await api(`/api/tasks/${encodeURIComponent(tid)}/transition`, {
          method: 'POST',
          body: JSON.stringify({ status: 'cancelled', actor: 'human', close_reason: closeReason })
        });
        closeModal();
        toast(`"${truncText(task.title || '할일', 22)}" 안 하기로 바꿨어요`, 'ok', {
          label: '되돌리기',
          onClick: async () => {
            try {
              await api(`/api/tasks/${encodeURIComponent(tid)}/transition`, {
                method: 'POST',
                body: JSON.stringify({ status: 'queued', actor: 'human' })
              });
              toast('할일을 대기 목록으로 다시 살렸어요.', 'ok');
              await refreshAll();
              if (typeof opts.onDone === 'function') await opts.onDone();
            } catch (err) { toast(err.message || '다시 살리지 못했어요.', 'err'); }
          }
        });
        await refreshAll();
        if (typeof opts.onDone === 'function') await opts.onDone();
      } catch (err) {
        if (errBox) {
          errBox.textContent = err.message || '취소 처리에 실패했어요.';
          errBox.hidden = false;
        }
        toast(err.message || '취소 처리에 실패했어요.', 'err');
      }
    });
    const submitBtn = document.getElementById('btnSubmitModal');
    const cancelBtn = document.getElementById('btnCancelModal');
    if (submitBtn) {
      submitBtn.textContent = isActive ? '멈추고 안 하기로' : '안 하기로';
      submitBtn.classList.remove('primary');
      submitBtn.classList.add('danger');
    }
    if (cancelBtn) cancelBtn.textContent = '닫기';
    const noteInp = document.getElementById('cancelTaskNote');
    noteInp?.addEventListener('keydown', e => {
      const ime = (typeof isImeComposing === "function") ? isImeComposing(e) : Boolean(e && (e.isComposing || e.keyCode === 229 || e.which === 229));
      if (ime) return;
      if (e.key === 'Enter') {
        e.preventDefault();
        document.getElementById('btnSubmitModal')?.click();
      }
    });
  }

  function openCancelMilestoneModal(milestone, opts = {}) {
    if (!milestone || !milestone.milestone_id) return;
    const mid = String(milestone.milestone_id);
    const bodyHtml = `
      <div style="display:flex;flex-direction:column;gap:10px">
        <div style="font-size:13px"><b>${esc(milestone.title || '목표')}</b>을(를) ‘안 하기로’ 바꿀까요?</div>
        <div class="muted" style="font-size:12px">‘취소됨’ 상태로 바뀌며 지연·위험 표시에서 빠집니다. 언제든 ‘다시 살리기’로 되돌릴 수 있어요.</div>
        <div id="cancelMsErr" class="pt-inline-err" role="alert" hidden></div>
      </div>
    `;
    openModal('목표 안 하기로', bodyHtml, async () => {
      const errBox = document.getElementById('cancelMsErr');
      const prevStatus = String(milestone.status || 'active');
      try {
        await api(`/api/milestones/${encodeURIComponent(mid)}`, {
          method: 'PATCH',
          body: JSON.stringify({ status: 'cancelled' })
        });
        closeModal();
        toast(`"${truncText(milestone.title || '목표', 22)}" 안 하기로 바꿨어요`, 'ok', {
          label: '되돌리기',
          onClick: async () => {
            try {
              await api(`/api/milestones/${encodeURIComponent(mid)}`, {
                method: 'PATCH',
                body: JSON.stringify({ status: prevStatus === 'cancelled' ? 'active' : prevStatus })
              });
              toast('목표를 다시 살렸어요.', 'ok');
              await refreshAll();
              if (typeof opts.onDone === 'function') await opts.onDone();
            } catch (err) { toast(err.message || '다시 살리지 못했어요.', 'err'); }
          }
        });
        await refreshAll();
        if (typeof opts.onDone === 'function') await opts.onDone();
      } catch (err) {
        if (errBox) {
          errBox.textContent = err.message || '목표 취소 처리에 실패했어요.';
          errBox.hidden = false;
        }
        toast(err.message || '목표 취소 처리에 실패했어요.', 'err');
      }
    });
    const submitBtn = document.getElementById('btnSubmitModal');
    const cancelBtn = document.getElementById('btnCancelModal');
    if (submitBtn) {
      submitBtn.textContent = '안 하기로';
      submitBtn.classList.remove('primary');
      submitBtn.classList.add('danger');
    }
    if (cancelBtn) cancelBtn.textContent = '닫기';
  }
  function getActiveWbsMilestoneFilter() {
    const fromState = String((state && (state.milestoneId || state.selectedMilestone)) || '').trim();
    if (fromState) return fromState;
    try {
      const h = String(window.location.hash || '');
      const qi = h.indexOf('?');
      if (qi >= 0) {
        const hm = new URLSearchParams(h.slice(qi + 1)).get('milestone');
        if (hm && hm.trim()) return hm.trim();
      }
      if (state && state.milestoneId === undefined && state.selectedMilestone === undefined) {
        const sm = new URLSearchParams(window.location.search || '').get('milestone');
        if (sm && sm.trim()) return sm.trim();
      }
    } catch {}
    return '';
  }

  // 홈(04a-home-model.js)의 세는 법과 일치: 취소됨·승인 전 제안 제외
  function wbsIsUnapprovedProposal(t) {
    if (!t || typeof t !== 'object') return false;
    if (t.pending_approval === true) return true;
    if (String(t.proposal_status || '').trim().toLowerCase() === 'pending') return true;
    const proposer = String(t.proposed_by_person_id || '').trim();
    if (!proposer) return false;
    const approvedAt = t.approved_at;
    const isApproved = approvedAt !== null && approvedAt !== undefined && approvedAt !== '' && Number.isFinite(Number(approvedAt));
    return !isApproved;
  }

  function wbsIsCountableTask(t) {
    if (!t || typeof t !== 'object') return false;
    if (String(t.status || '').trim().toLowerCase() === 'cancelled') return false;
    return !wbsIsUnapprovedProposal(t);
  }

  function wbsIsDoingTask(t) {
    if (!wbsIsCountableTask(t)) return false;
    const st = String(t.status || '').trim().toLowerCase();
    return st === 'running' || st === 'dispatched' || st === 'accepted';
  }

  function wbsStatusLabel(st) {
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
      at_risk: '늦어질 수 있음'
    };
    return map[String(st || '').trim().toLowerCase()] || taskStatusKo(st);
  }

  function wbsParseDueMs(dueAt) {
    if (dueAt === null || dueAt === undefined || dueAt === '' || typeof dueAt === 'boolean') return null;
    if (typeof parseKoTimestamp === 'function') {
      const p = parseKoTimestamp(dueAt);
      if (p !== null && Number.isFinite(p) && p > 0) return p;
    }
    const n = Number(dueAt);
    if (Number.isFinite(n) && n > 0) return n < 1e11 ? n * 1000 : n;
    const parsed = Date.parse(String(dueAt));
    return Number.isFinite(parsed) && parsed > 0 ? parsed : null;
  }

  function wbsLocalDayIndex(ms) {
    const d = new Date(ms);
    if (Number.isNaN(d.getTime())) return null;
    return Math.round(Date.UTC(d.getFullYear(), d.getMonth(), d.getDate()) / 86400000);
  }

  function wbsDueMeta(dueAt, nowMs = Date.now()) {
    const dueMs = wbsParseDueMs(dueAt);
    if (dueMs === null) return null;
    if (typeof hmDueCalendarMeta === 'function') {
      return hmDueCalendarMeta(dueMs, nowMs);
    }
    const dueDay = wbsLocalDayIndex(dueMs);
    const nowDay = wbsLocalDayIndex(nowMs);
    if (dueDay === null || nowDay === null) return null;
    const diff = dueDay - nowDay;
    if (diff === 0) {
      if (dueMs >= nowMs) {
        return { daysLeft: 0, daysOverdue: 0, isLate: false, isTodayPast: false, dueLabel: '오늘까지예요', dueBadge: '오늘' };
      }
      return { daysLeft: 0, daysOverdue: 0, isLate: true, isTodayPast: true, dueLabel: '오늘 마감이 지났어요', dueBadge: '오늘 지남' };
    }
    if (diff < 0) {
      const over = -diff;
      return { daysLeft: diff, daysOverdue: over, isLate: true, isTodayPast: false, dueLabel: `${over}일 늦었어요`, dueBadge: `${over}일 지남` };
    }
    const badge = typeof formatDueKo === 'function' ? formatDueKo(dueMs, nowMs) : (diff === 1 ? '내일' : diff <= 7 ? `${diff}일 남음` : fmtKoreanMonthDay(dueMs));
    return { daysLeft: diff, daysOverdue: 0, isLate: false, isTodayPast: false, dueLabel: diff === 1 ? '내일까지예요' : `${diff}일 남았어요`, dueBadge: badge };
  }

  function wbsFormatDaysLate(dueAt, nowMs = Date.now()) {
    const meta = wbsDueMeta(dueAt, nowMs);
    if (!meta) return '';
    if (meta.isLate) return meta.dueBadge || (meta.daysOverdue > 0 ? `${meta.daysOverdue}일 지남` : '오늘 지남');
    if (typeof formatDueKo === 'function') {
      const f = formatDueKo(dueAt, nowMs);
      if (f) return f;
    }
    return meta.dueBadge || '';
  }

  function wbsEstimateTextPx(str) {
    let px = 0;
    for (const ch of String(str || '')) {
      const code = ch.codePointAt(0) || 0;
      px += (code >= 0x1100 && code <= 0xD7AF) || (code >= 0x3000 && code <= 0x9FFF) ? 10.5 : 6.2;
    }
    return px;
  }

  function wbsTaskDoneTimestamp(t) {
    if (!t || typeof t !== 'object') return null;
    const raw = t.closed_at ?? t.completed_at ?? t.updated_at;
    return wbsParseDueMs(raw);
  }

  function wbsFlattenMilestoneTasks(ms) {
    const out = [];
    const seen = new Set();
    const walk = list => {
      (list || []).forEach(t => {
        if (!t || !t.task_id) return;
        const tid = String(t.task_id);
        if (!seen.has(tid) && wbsIsCountableTask(t)) {
          seen.add(tid);
          out.push(t);
        }
        if (Array.isArray(t.children) && t.children.length) walk(t.children);
      });
    };
    walk(ms && ms.tasks);
    return out;
  }

  function wbsIsDoneInLast14Days(t, nowMs = Date.now(), dayMs = 86400000) {
    if (!t || !isTaskProgressDoneStatus(t.status)) return false;
    const ts = wbsTaskDoneTimestamp(t);
    if (ts === null) return false;
    return ts >= nowMs - 14 * dayMs && ts <= nowMs + dayMs;
  }

  function wbsComputeMilestoneForecast(ms, projectDone14d, nowMs = Date.now(), dayMs = 86400000) {
    if (!ms || String(ms.status || '').toLowerCase() === 'cancelled') return null;
    const msTasks = wbsFlattenMilestoneTasks(ms);
    if (!msTasks.length) return null;
    const remaining = msTasks.filter(t => !isTaskProgressDoneStatus(t.status));
    if (!remaining.length) {
      return { kind: 'done', label: '다 끝났어요', isLateEta: false, blockedCnt: 0, lateCnt: 0, title: '남은 할일이 없어요.' };
    }
    const msDone14d = msTasks.filter(t => wbsIsDoneInLast14Days(t, nowMs, dayMs)).length;
    const sampleDone = msDone14d >= 5 ? msDone14d : Number(projectDone14d || 0);
    const blockedCnt = remaining.filter(t => {
      const st = String(t.status || '').trim().toLowerCase();
      return st === 'blocked' || st === 'failed';
    }).length;
    const lateCnt = remaining.filter(t => {
      const meta = wbsDueMeta(t.due_at, nowMs);
      return Boolean(meta && meta.isLate);
    }).length;
    if (sampleDone < 5) {
      return {
        kind: 'early',
        label: '아직 셈하기 일러요',
        isLateEta: false,
        blockedCnt,
        lateCnt,
        title: `최근 14일 끝난 할일이 ${sampleDone}개라 아직 날짜를 셈하기 일러요 (5개 이상부터 계산해요).`
      };
    }
    const ratePerDay = sampleDone / 14;
    const daysNeeded = Math.max(1, Math.ceil(remaining.length / ratePerDay));
    const etaMs = nowMs + daysNeeded * dayMs;
    const etaDate = new Date(etaMs);
    const etaStr = `${etaDate.getMonth() + 1}월 ${etaDate.getDate()}일`;
    const dueMs = wbsParseDueMs(ms.due_at);
    let lateDays = 0;
    if (dueMs !== null) {
      const etaDay = wbsLocalDayIndex(etaMs);
      const dueDay = wbsLocalDayIndex(dueMs);
      if (etaDay !== null && dueDay !== null && etaDay > dueDay) lateDays = etaDay - dueDay;
    }
    const label = lateDays > 0 ? `이대로면 ${etaStr}쯤, ${lateDays}일 늦어요` : `이대로면 ${etaStr}쯤`;
    const basis = msDone14d >= 5 ? `이 목표 최근 14일 완료 ${msDone14d}개` : `전체 최근 14일 완료 ${sampleDone}개`;
    return {
      kind: 'eta',
      label,
      isLateEta: lateDays > 0,
      blockedCnt,
      lateCnt,
      title: `${basis} 기준 · 남은 할일 ${remaining.length}개`
    };
  }

  function wbsRenderForecastHtml(ms, forecast) {
    if (!forecast || !forecast.label) return '';
    const mid = esc(ms.milestone_id);
    const causes = [];
    if (forecast.blockedCnt > 0) {
      causes.push(`<button type="button" class="wbs-fc-cause" data-wbs-forecast-filter="blocked" data-wbs-forecast-ms="${mid}" aria-label="막힌 할일 ${forecast.blockedCnt}개 보기" style="appearance:none;-webkit-appearance:none;background:transparent;border:0;padding:0 1px;color:var(--red);font:inherit;font-weight:700;cursor:pointer;text-decoration:underline;text-underline-offset:2px">막힘 ${forecast.blockedCnt}</button>`);
    }
    if (forecast.lateCnt > 0) {
      causes.push(`<button type="button" class="wbs-fc-cause" data-wbs-forecast-filter="overdue" data-wbs-forecast-ms="${mid}" aria-label="늦은 할일 ${forecast.lateCnt}개 보기" style="appearance:none;-webkit-appearance:none;background:transparent;border:0;padding:0 1px;color:var(--red);font:inherit;font-weight:700;cursor:pointer;text-decoration:underline;text-underline-offset:2px">늦음 ${forecast.lateCnt}</button>`);
    }
    const causeHtml = causes.length ? ` · ${causes.join(', ')} 때문이에요` : '';
    const color = forecast.isLateEta ? 'var(--red)' : 'var(--soft)';
    const plainCause = [
      forecast.blockedCnt > 0 ? `막힘 ${forecast.blockedCnt}` : '',
      forecast.lateCnt > 0 ? `늦음 ${forecast.lateCnt}` : ''
    ].filter(Boolean).join(', ');
    const fullTip = `${forecast.label}${plainCause ? ` · ${plainCause} 때문이에요` : ''} (${forecast.title || ''})`;
    return `<div class="wbs-ms-forecast tabular-nums" title="${esc(fullTip)}" style="font-size:10.5px;font-weight:${forecast.isLateEta ? '700' : '500'};color:${color};white-space:nowrap;overflow:hidden;text-overflow:ellipsis;line-height:1.25">${esc(forecast.label)}${causeHtml}</div>`;
  }

  function fmtWbsTaskOwner(t) {
    if (!hasTaskAssignee(t)) return { label: '맡은 쪽 없음', isHuman: false, unassigned: true };
    const isHuman = isHumanAssignedTask(t);
    const rawId = isHuman ? (t.assignee_person_id || t.assignee_id || '') : (t.assignee_id || '');
    const resolved = resolvePeerDisplayName(rawId, t);
    if (!resolved || resolved === '-' || /^mcp-[a-f0-9-]+$/i.test(resolved)) {
      return { label: isHuman ? '사람' : '컴퓨터', isHuman, unassigned: false };
    }
    return { label: resolved, isHuman, unassigned: false };
  }

  function wbsIsDoneOrCancelledStatus(st) {
    const s = String(st || '').trim().toLowerCase();
    return s === 'done' || s === 'human_closed' || s === 'cancelled';
  }

  function wbsTaskUrgencyRank(t, nowMs = Date.now()) {
    const st = String(t && t.status || '').trim().toLowerCase();
    if (st === 'blocked' || st === 'failed') return 0;
    const isLate = Boolean(t && t.due_at && Number(t.due_at) < nowMs && !wbsIsDoneOrCancelledStatus(st));
    if (isLate) return 0;
    if (st === 'running' || st === 'dispatched' || st === 'accepted') return 1;
    if (st === 'verifying' || st === 'verified') return 2;
    return 3;
  }

  function wbsSubjectParticle(word) {
    const s = String(word || '').trim();
    if (!s) return '이';
    const ch = s.charCodeAt(s.length - 1);
    if (ch >= 0xAC00 && ch <= 0xD7A3) return ((ch - 0xAC00) % 28 === 0) ? '가' : '이';
    return '이';
  }

  function wbsClearSearchInputUi() {
    state.search = '';
    const sInp = document.getElementById('globalSearchInput');
    const sClr = document.getElementById('btnClearSearch');
    const sKbd = document.getElementById('searchKbdHint');
    if (sInp) sInp.value = '';
    if (sClr) sClr.hidden = true;
    if (sKbd) sKbd.hidden = false;
  }

  function buildWbsRows() {
    const wbs = state.wbs || { milestones: [], unscheduled_tasks: [], edges: [], range: {} };
    state.wbsDoneExpanded = state.wbsDoneExpanded || new Set();
    const nowMs = Date.now();
    const activeMsId = getActiveWbsMilestoneFilter();
    const milestones = activeMsId
      ? (wbs.milestones || []).filter(ms => String(ms.milestone_id || '') === activeMsId)
      : (wbs.milestones || []);
    const unscheduled = activeMsId
      ? (wbs.unscheduled_tasks || []).filter(t => String(t.milestone_id || '') === activeMsId)
      : (wbs.unscheduled_tasks || []);
    const rows = [];
    const compareRemaining = (a, b) => {
      const uDiff = wbsTaskUrgencyRank(a, nowMs) - wbsTaskUrgencyRank(b, nowMs);
      if (uDiff) return uDiff;
      const sDiff = wbsSafeSortOrder(a.sort_order) - wbsSafeSortOrder(b.sort_order);
      if (sDiff) return sDiff;
      return (Number(a.created_at) || 0) - (Number(b.created_at) || 0);
    };
    const compareDone = (a, b) => (Number(b.updated_at || b.completed_at || 0) - Number(a.updated_at || a.completed_at || 0));
    milestones.forEach(ms => {
      const msCollapsed = state.wbsCollapsed.has(`M:${ms.milestone_id}`);
      rows.push({ kind: 'milestone', id: ms.milestone_id, data: ms, depth: 0, collapsed: msCollapsed });
      if (!msCollapsed) {
        const tasks = ms.tasks || [];
        const byId = new Map();
        const registerAll = list => {
          (list || []).forEach(t => {
            byId.set(t.task_id, t);
            if (Array.isArray(t.children) && t.children.length) registerAll(t.children);
          });
        };
        registerAll(tasks);

        const childrenMap = new Map();
        const roots = [];
        tasks.forEach(t => {
          if (t.parent_task_id && byId.has(t.parent_task_id)) {
            if (!childrenMap.has(t.parent_task_id)) childrenMap.set(t.parent_task_id, []);
            childrenMap.get(t.parent_task_id).push(t);
          } else {
            roots.push(t);
          }
        });
        const activeRoots = roots.filter(r => !wbsIsDoneOrCancelledStatus(r.status)).sort(compareRemaining);
        const doneRoots = roots.filter(r => wbsIsDoneOrCancelledStatus(r.status)).sort(compareDone);
        const collectSubRows = (t, depth, out) => {
          const nestedKids = Array.isArray(t.children) ? t.children : [];
          const flatKids = childrenMap.get(t.task_id) || [];
          const seen = new Set(nestedKids.map(k => k.task_id));
          const kids = [...nestedKids, ...flatKids.filter(k => !seen.has(k.task_id))];
          const collapsed = state.wbsCollapsed.has(`T:${t.task_id}`);
          if (matchSearch(t.task_id, t.title, t.area_name, t.assignee_id)) {
            out.push({ kind: 'task', id: t.task_id, data: t, depth, hasKids: kids.length > 0, collapsed });
          }
          if (!collapsed) {
            kids.slice().sort(compareRemaining).forEach(k => collectSubRows(k, depth + 1, out));
          }
        };
        activeRoots.forEach(r => collectSubRows(r, 1, rows));
        const doneRows = [];
        doneRoots.forEach(r => collectSubRows(r, 1, doneRows));
        if (doneRows.length > 0) {
          const doneOpen = state.wbsDoneExpanded.has(String(ms.milestone_id));
          rows.push({
            kind: 'done-toggle',
            id: `DONE:${ms.milestone_id}`,
            milestoneId: String(ms.milestone_id),
            count: doneRows.length,
            open: doneOpen,
            depth: 1,
            data: { title: `끝난 할일 ${doneRows.length}개` }
          });
          if (doneOpen) doneRows.forEach(dr => rows.push(dr));
        }
      }
    });
    if (unscheduled.length) {
      const sortedUnsched = unscheduled.slice().sort((a, b) => {
        const aDone = wbsIsDoneOrCancelledStatus(a.status);
        const bDone = wbsIsDoneOrCancelledStatus(b.status);
        if (aDone !== bDone) return aDone ? 1 : -1;
        return aDone ? compareDone(a, b) : compareRemaining(a, b);
      });
      sortedUnsched.forEach(t => {
        if (matchSearch(t.task_id, t.title, t.area_name, t.assignee_id)) {
          rows.push({ kind: 'task', id: t.task_id, data: t, depth: 0, hasKids: false, collapsed: false });
        }
      });
    }
    return rows;
  }

  function readWbsColMap() {
    try {
      const v = JSON.parse(localStorage.getItem('pt.wbs.colWidths') || '{}');
      return v && typeof v === 'object' && !Array.isArray(v) ? v : {};
    } catch { return {}; }
  }

  function renderWbsView(el) {
    const prevPane = state._lastWbsPane || state.mobWbsPane || 'tree';
    const curPane = (state.wbsViewMode === 'calendar' || state.mobWbsPane === 'calendar') ? 'calendar' : (state.mobWbsPane || 'tree');
    const changedPane = prevPane !== curPane;
    state._lastWbsPane = curPane;
    renderPreservingScroll(el, () => {
    if (curPane === 'calendar') {
      state.wbsViewMode = 'calendar';
      state.mobWbsPane = 'calendar';
      renderWbsCalendarView(el);
      return;
    }
    const wbs = state.wbs || { milestones: [], edges: [], range: {} };
    const allRows = buildWbsRows();
    const nowMs = Date.now();
    const DAY = 86400000;
    const isRowOverdue = r => {
      if (r.kind === 'done-toggle') return false;
      if (r.kind === 'milestone' && r.data && r.data.health) {
        return r.data.health === 'late';
      }
      if (r.kind === 'task' && !wbsIsCountableTask(r.data)) return false;
      const st = String(r.data.status || '').trim().toLowerCase();
      if (st === 'done' || st === 'human_closed' || st === 'cancelled') return false;
      const meta = wbsDueMeta(r.data.due_at, nowMs);
      return Boolean(meta && meta.isLate);
    };
    const isRowBlocked = r => {
      if (r.kind !== 'task' || !wbsIsCountableTask(r.data)) return false;
      return r.data.status === 'blocked' || r.data.status === 'failed';
    };
    const isRowRunning = r => r.kind === 'task' && wbsIsDoingTask(r.data);
    state.wbsQuickFilter = state.wbsQuickFilter || 'all';
    state.wbsCriticalOnly = Boolean(state.wbsCriticalOnly);

    const rows = allRows.filter(r => {
      if (r.kind === 'done-toggle') return state.wbsQuickFilter === 'all';
      if (state.wbsQuickFilter === 'overdue') return isRowOverdue(r);
      if (state.wbsQuickFilter === 'blocked') return isRowBlocked(r);
      if (state.wbsQuickFilter === 'running') return isRowRunning(r);
      if (state.wbsQuickFilter === 'spec') return r.kind === 'milestone' || Boolean(r.data.spec_path || r.data.spec_url);
      return true;
    });
    const activeMsId = getActiveWbsMilestoneFilter();
    const msList = activeMsId
      ? (wbs.milestones || []).filter(m => String(m.milestone_id || '') === activeMsId)
      : (wbs.milestones || []);
    const allProjectMs = wbs.milestones || [];
    const allProjectTasksMap = new Map();
    const collectAllUnfiltered = list => {
      (list || []).forEach(t => {
        if (!t || !t.task_id) return;
        if (!allProjectTasksMap.has(t.task_id) && wbsIsCountableTask(t)) allProjectTasksMap.set(t.task_id, t);
        if (Array.isArray(t.children) && t.children.length) collectAllUnfiltered(t.children);
      });
    };
    allProjectMs.forEach(m => collectAllUnfiltered(m.tasks || []));
    collectAllUnfiltered(wbs.unscheduled_tasks || []);
    const allProjectTasksArr = Array.from(allProjectTasksMap.values());
    const projectDone14d = allProjectTasksArr.filter(t => wbsIsDoneInLast14Days(t, nowMs, DAY)).length;
    const allProjectTasksCount = allProjectTasksMap.size;
    const allProjectTotalItems = allProjectMs.length + allProjectTasksCount;
    const wbsSearchQuery = String(state.search || '').trim();
    const wbsHasSearch = wbsSearchQuery.length > 0;
    const wbsHasAnyFilter = wbsHasSearch || (state.wbsQuickFilter && state.wbsQuickFilter !== 'all') || Boolean(activeMsId);
    const countableTasksMap = new Map();
    const collectCountable = list => {
      (list || []).forEach(t => {
        if (!t || !t.task_id) return;
        if (!countableTasksMap.has(t.task_id) && matchSearch(t.task_id, t.title, t.area_name, t.assignee_id) && wbsIsCountableTask(t)) {
          countableTasksMap.set(t.task_id, t);
        }
        if (Array.isArray(t.children) && t.children.length) collectCountable(t.children);
      });
    };
    msList.forEach(m => collectCountable(m.tasks || []));
    const unschedForCount = activeMsId
      ? (wbs.unscheduled_tasks || []).filter(t => String(t.milestone_id || '') === activeMsId)
      : (wbs.unscheduled_tasks || []);
    collectCountable(unschedForCount);
    const countableTasksArr = Array.from(countableTasksMap.values());
    const cntTotal = countableTasksArr.length;
    const cntRunning = countableTasksArr.filter(wbsIsDoingTask).length;
    const cntBlocked = countableTasksArr.filter(t => t.status === 'blocked' || t.status === 'failed').length;
    const cntOverdue = allRows.filter(isRowOverdue).length;
    const cntSpec = countableTasksArr.filter(t => t.spec_path || t.spec_url).length;
    const broadcastedCnt = msList.filter(m => m.last_broadcast_at).length;

    // 타임라인 범위 계산
    let minMs = wbs.range?.min_start_at ? Number(wbs.range.min_start_at) - DAY : nowMs - DAY * 5;
    let maxMs = wbs.range?.max_due_at ? Number(wbs.range.max_due_at) + DAY * 2 : nowMs + DAY * 14;
    if (state.wbsZoom === 'day') { minMs = nowMs - DAY * 3; maxMs = nowMs + DAY * 10; }
    else if (state.wbsZoom === 'week') { minMs = Math.min(minMs, nowMs - DAY * 4); maxMs = Math.max(maxMs, nowMs + DAY * 12); }
    if (maxMs <= minMs) maxMs = minMs + DAY * 14;
    const totalMs = maxMs - minMs;

    const existingGanttW = el.querySelector('#wbsGanttScroll')?.clientWidth;
    const fitWidth = Math.max(300, existingGanttW ? existingGanttW - 2 : Math.floor((el.clientWidth || 720) * 0.44) - 4);
    const pxPerDay = state.wbsZoom === 'day' ? 54 : 32;
    const canvasWidth = state.wbsZoom === 'all'
      ? fitWidth
      : Math.max(fitWidth, Math.ceil((totalMs / DAY) * pxPerDay));
    const msToX = ms => ((Number(ms) - minMs) / totalMs) * canvasWidth;

    // 날짜 눈금 & 주말 음영 (R04-02)
    const ticks = [];
    const weekendBands = [];
    const startDay = new Date(minMs); startDay.setHours(0, 0, 0, 0);
    const totalDays = Math.max(1, totalMs / DAY);
    const minTickPx = 46;
    const stepDays = Math.max(1, Math.ceil((minTickPx / Math.max(1, canvasWidth)) * totalDays));
    for (let t = startDay.getTime(); t <= maxMs; t += DAY) {
      const dow = new Date(t).getDay();
      if ((state.wbsZoom === 'day' || state.wbsZoom === 'week') && (dow === 0 || dow === 6)) {
        const wx = Math.max(0, msToX(t));
        const ww = Math.max(6, Math.min(canvasWidth - wx, msToX(t + DAY) - wx));
        weekendBands.push(`<div class="gantt-weekend" style="left:${wx}px;width:${ww}px" title="주말"></div>`);
      }
    }
    for (let t = startDay.getTime(); t <= maxMs; t += DAY * stepDays) {
      const x = msToX(t);
      if (x >= 0 && x <= canvasWidth - 32) {
        ticks.push(`<div class="gantt-tick" style="left:${x}px">${fmtDate(t)}</div>`);
      }
    }
    const nowX = msToX(nowMs);
    const nowLblStyle = nowX > canvasWidth - 42 ? 'left:auto;right:3px;' : '';

    // 바 좌표 맵 (SVG 의존선 계산용)
    const barPosMap = new Map();
    rows.forEach((r, idx) => {
      const s = r.data.start_at || r.data.created_at || minMs;
      const e = r.data.due_at || (Number(s) + DAY * 2);
      const x1 = Math.max(0, msToX(s));
      const x2 = Math.max(x1 + 20, msToX(e));
      if (r.kind === 'task') barPosMap.set(r.id, { idx, x1, x2, y: idx * 42 + 21 });
    });

    state.wbsCurveMode = state.wbsCurveMode || 'curve';
    const kdxRows = (typeof rows !== 'undefined' && Array.isArray(rows)) ? rows : [];
    const kdxRowById = new Map();
    const kdxIndexRow = row => {
      if (!row || typeof row !== 'object') return;
      const rec = row.data && typeof row.data === 'object' ? row.data : {};
      [row.id, row.task_id, row.milestone_id, rec.id, rec.task_id, rec.milestone_id]
        .filter(v => v !== undefined && v !== null && v !== '')
        .forEach(v => {
          const key = String(v);
          if (!kdxRowById.has(key)) kdxRowById.set(key, row);
        });
    };
    kdxRows.forEach(kdxIndexRow);
    const kdxIndexItems = val => {
      if (!Array.isArray(val)) return;
      val.forEach(item => {
        if (item && typeof item === 'object' && (item.data || item.status || item.task_id || item.milestone_id)) kdxIndexRow(item);
      });
    };
    Object.values(state || {}).forEach(v => {
      kdxIndexItems(v);
      if (v && typeof v === 'object' && !Array.isArray(v)) Object.values(v).forEach(kdxIndexItems);
    });
    const kdxMsVal = v => {
      if (v === undefined || v === null || v === '') return NaN;
      const n = Number(v);
      if (Number.isFinite(n) && n > 0) return n < 100000000000 ? n * 1000 : n;
      const parsed = Date.parse(v);
      return Number.isFinite(parsed) ? parsed : NaN;
    };
    const kdxCritRow = row => {
      if (!row || typeof row !== 'object') return false;
      const rec = row.data && typeof row.data === 'object' ? row.data : row;
      const st = String(rec.status || row.status || '');
      if (st === 'blocked' || st === 'failed') return true;
      if (row.overdue === true || rec.overdue === true) return true;
      if (st === 'done' || st === 'verified') return false;
      const endVal = rec.end_ms ?? rec.endMs ?? rec.end_at ?? rec.endAt ?? rec.end_date ?? rec.endDate ?? rec.due_ms ?? rec.dueMs ?? rec.due_date ?? rec.dueDate ?? rec.deadline_ms ?? rec.deadlineMs ?? rec.deadline;
      const endMs = kdxMsVal(endVal);
      return Number.isFinite(endMs) && endMs < Date.now();
    };
    const svgPaths = (wbs.edges || []).map(edge => {
      const a = barPosMap.get(edge.from_task_id);
      const b = barPosMap.get(edge.to_task_id);
      if (!a || !b) return '';
      const midX = Math.min(canvasWidth - 6, a.x2 + 8);
      const rowA = kdxRowById.get(String(edge.from_task_id));
      const rowB = kdxRowById.get(String(edge.to_task_id));
      const isCritEdge = kdxCritRow(rowA) || kdxCritRow(rowB);
      let d;
      if (state.wbsCurveMode === 'ortho') {
        d = `M ${a.x2} ${a.y} L ${midX} ${a.y} L ${midX} ${b.y} L ${b.x1} ${b.y}`;
      } else {
        const dx = Math.max(18, Math.abs(b.x1 - a.x2) * 0.45);
        d = `M ${a.x2} ${a.y} C ${a.x2 + dx} ${a.y}, ${b.x1 - dx} ${b.y}, ${b.x1} ${b.y}`;
      }
      return `<path class="kdx-gantt-path ${isCritEdge ? 'is-crit' : ''}" d="${d}" fill="none" stroke-dasharray="4 3" marker-end="url(#wbsArrow)"/>`;
    }).join('');

    const mobPane = state.mobWbsPane === 'timeline' ? 'timeline' : 'tree';
    const wbsQfActive = state.wbsQuickFilter && state.wbsQuickFilter !== 'all';
    el.innerHTML = `
      <div class="mob-wbs-seg" id="mobWbsSegSwitch" role="group" aria-label="모바일 WBS 보기 전환">
        <button type="button" data-mob-wbs-seg="tree" class="${mobPane === 'tree' ? 'active' : ''}" aria-pressed="${mobPane === 'tree' ? 'true' : 'false'}">트리</button>
        <button type="button" data-mob-wbs-seg="timeline" class="${mobPane === 'timeline' ? 'active' : ''}" aria-pressed="${mobPane === 'timeline' ? 'true' : 'false'}">타임라인</button>
        <button type="button" data-mob-wbs-seg="calendar" aria-pressed="false">캘린더</button>
      </div>
      <div class="toolbar wbs-toolbar">
        <div class="toolbar-left mob-scroll-strip wbs-toolbar-actions">
          <div class="seg-pill work-view-seg" id="wbsModeSwitch" role="group" aria-label="목표·일정 보기 방식 전환">
            <button type="button" data-wbsmode="gantt" class="${state.wbsViewMode === 'gantt' ? 'active' : ''}" aria-pressed="${state.wbsViewMode === 'gantt' ? 'true' : 'false'}">WBS·간트</button>
            <button type="button" data-wbsmode="calendar" class="${state.wbsViewMode === 'calendar' ? 'active' : ''}" aria-pressed="${state.wbsViewMode === 'calendar' ? 'true' : 'false'}">캘린더</button>
          </div>
          <button class="btn sm primary" id="btnWbsAddMs">+ 목표</button>
          <button class="btn sm" id="btnWbsAddTask">+ 할일</button>
          <div class="seg-pill" id="wbsZoomSwitch" title="단축키: + / - / 0">
            <button type="button" data-zoom="day" class="${state.wbsZoom === 'day' ? 'active' : ''}">일간</button>
            <button type="button" data-zoom="week" class="${state.wbsZoom === 'week' ? 'active' : ''}">주간</button>
            <button type="button" data-zoom="all" class="${state.wbsZoom === 'all' ? 'active' : ''}">전체</button>
          </div>
          <button class="btn sm" id="btnWbsToday" title="오늘 기준선으로 스크롤">오늘로</button>
          <details class="wbs-opts-menu" id="wbsOptsMenu">
            <summary class="btn xs ghost" title="표시 옵션 열기">표시 ▾</summary>
            <div class="wbs-opts-pop">
              <button class="btn xs ghost" id="btnWbsExpandAll" title="모든 목표·할일 펼치기">펼침</button>
              <button class="btn xs ghost" id="btnWbsCollapseAll" title="모든 목표 접기">접기</button>
              <button class="btn xs ${state.wbsCriticalOnly ? 'danger' : ''}" id="btnWbsCritOnly" aria-pressed="${state.wbsCriticalOnly ? 'true' : 'false'}" title="늦음·막힘 강조">막힘·늦음 강조</button>
              <button type="button" class="btn xs ghost" id="btnWbsCurveToggle" title="의존선 모양 전환 (유선형 ↔ 직각선)">${state.wbsCurveMode === 'ortho' ? '└ 직각선' : '〰 유선형'}</button>
              <button type="button" class="pf-pill ${state.wbsQuickFilter === 'spec' ? 'active' : ''}" data-wbs-qf="spec">설계 연결됨 <span class="cnt tabular-nums">${cntSpec}</span></button>
            </div>
          </details>
        </div>
        <div class="toolbar-right mob-scroll-strip">
          <div class="pf-pills" role="group" aria-label="목표·일정 거르기">
            <button type="button" class="pf-pill ${state.wbsQuickFilter === 'all' ? 'active' : ''}" data-wbs-qf="all">전체 <span class="cnt tabular-nums">${cntTotal}</span></button>
            <button type="button" class="pf-pill ${state.wbsQuickFilter === 'running' ? 'active' : ''}" data-wbs-qf="running">하는 중 <span class="cnt tabular-nums">${cntRunning}</span></button>
            <button type="button" class="pf-pill ${state.wbsQuickFilter === 'blocked' ? 'active' : ''}" data-wbs-qf="blocked">막힘 <span class="cnt tabular-nums">${cntBlocked}</span></button>
            ${(cntOverdue > 0 || state.wbsQuickFilter === 'overdue') ? `<button type="button" class="pf-pill ${state.wbsQuickFilter === 'overdue' ? 'active' : ''}" data-wbs-qf="overdue">늦음 <span class="cnt tabular-nums">${cntOverdue}</span></button>` : ''}
            ${wbsQfActive ? `<button type="button" class="btn xs danger-outline wbs-qf-clear-chip mob-only" id="btnWbsQfClear">거르기 해제 ×</button>` : ''}
          </div>
          <span class="badge wbs-bcast-summary tabular-nums ${broadcastedCnt === msList.length && msList.length > 0 ? 'ok' : 'warn'}" title="컴퓨터에 공지된 목표 수">팀 공지 ${broadcastedCnt}/${msList.length}</span>
        </div>
      </div>

      <div class="wbs-wrap${(() => {
        try {
          const cw = readWbsColMap();
          const cls = [];
          const fixedKeys = ['owner', 'dates', 'stat', 'act'].filter(k => Number.isFinite(cw[k]));
          if (fixedKeys.length) cls.push('wbs-col-custom');
          return cls.length ? ' ' + cls.join(' ') : '';
        } catch { return ''; }
      })()}" id="wbsSplitWrap" data-mob-pane="${mobPane}" style="${(() => {
        let sp = 46, cw = {};
        try { const s = Number(localStorage.getItem('pt.wbs.splitPct')); if (Number.isFinite(s) && s >= 26 && s <= 74) sp = s; } catch {}
        cw = readWbsColMap();
        const parts = [`--wbs-split:${sp}%`];
        if (cw.owner >= 44 && cw.owner <= 220) parts.push(`--wbs-col-owner:${cw.owner}px`);
        if (cw.dates >= 60 && cw.dates <= 220) parts.push(`--wbs-col-dates:${cw.dates}px`);
        if (cw.stat >= 44 && cw.stat <= 160) parts.push(`--wbs-col-stat:${cw.stat}px`);
        if (cw.act >= 44 && cw.act <= 180) parts.push(`--wbs-col-act:${cw.act}px`);
        return parts.join(';');
      })()}">
        <div class="wbs-left">
          <div class="wbs-thead">
            <div class="wbs-c-name">할일</div>
            <div class="wbs-c-owner"><span class="wbs-col-resizer is-left" data-wbs-col-resize="owner" data-wbs-col-edge="left" title="좌우로 드래그해 담당 폭 조절 (더블클릭 초기화)"></span>담당</div>
            <div class="wbs-c-dates"><span class="wbs-col-resizer is-left" data-wbs-col-resize="dates" data-wbs-col-edge="left" title="좌우로 드래그해 일정 폭 조절 (더블클릭 초기화)"></span>시작~마감</div>
            <div class="wbs-c-stat"><span class="wbs-col-resizer is-left" data-wbs-col-resize="stat" data-wbs-col-edge="left" title="좌우로 드래그해 상태 폭 조절 (더블클릭 초기화)"></span>상태</div>
            <div class="wbs-c-act"><span class="wbs-col-resizer is-left" data-wbs-col-resize="act" data-wbs-col-edge="left" title="좌우로 드래그해 조작 폭 조절 (더블클릭 초기화)"></span>조작</div>
          </div>
          ${rows.length ? rows.map(r => {
            const isSel = state.selected && state.selected.id === r.id;
            const pad = r.depth === 0 ? 6 : r.depth === 1 ? 14 : 14 + (r.depth - 1) * 14;
            if (r.kind === 'done-toggle') {
              return `
                <div class="wbs-row wbs-done-toggle-row" data-wbs-done-row="${esc(r.milestoneId)}" data-noref="done-toggle">
                  <div class="wbs-c-name" style="padding-left:${pad}px;--wbs-depth:${r.depth};grid-column:1 / -1">
                    <button type="button" class="btn xs ghost" data-wbs-done-toggle="${esc(r.milestoneId)}" aria-expanded="${r.open ? 'true' : 'false'}" style="font-weight:600;color:var(--soft)">${r.open ? '▾' : '▸'} 끝난 할일 ${r.count}개</button>
                  </div>
                </div>
              `;
            }
            if (r.kind === 'milestone') {
              const m = r.data;
              const mp = readHubProgress(m);
              const mpLbl = fmtMilestoneProgressLabel(m);
              const dueChangeLbl = fmtMilestoneDueChangeLabel(m);
              const rowLate = isRowOverdue(r);
              const lateLbl = rowLate ? (wbsFormatDaysLate(m.due_at, nowMs) || '마감 지남') : '';
              const msForecast = wbsComputeMilestoneForecast(m, projectDone14d, nowMs, DAY);
              const forecastHtml = wbsRenderForecastHtml(m, msForecast);
              const dateTitle = rowLate
                ? `${fmtIsoInput(m.start_at)} ~ ${fmtIsoInput(m.due_at)} · ${lateLbl} (눌러서 바꾸기)`
                : `${fmtIsoInput(m.start_at)} ~ ${fmtIsoInput(m.due_at)} (눌러서 바꾸기)`;
              return `
                <div class="wbs-row wbs-ms-row ms-row ${isSel ? 'selected' : ''}" data-wbs-row="ms" data-id="${esc(m.milestone_id)}" data-ref="milestone:${esc(m.milestone_id)}" data-nav-row="milestone:${esc(m.milestone_id)}">
                  <div class="wbs-c-name" style="padding-left:${pad}px;--wbs-depth:${r.depth}">
                    <button type="button" class="btn xs ghost" data-wbs-toggle="M:${esc(m.milestone_id)}" style="width:18px;padding:0;flex-shrink:0" aria-label="목표 접기 또는 펼치기">${r.collapsed ? '▸' : '▾'}</button>
                    <div style="display:flex;flex-direction:column;justify-content:center;min-width:0;flex:1 1 auto;overflow:hidden;gap:1px">
                      <div style="display:flex;align-items:center;gap:4px;min-width:0;overflow:hidden">
                        <button type="button" class="wbs-title-txt" data-wbs-open="ms:${esc(m.milestone_id)}" data-wbs-edit="ms:${esc(m.milestone_id)}" title="눌러서 상세 열기 · 더블클릭으로 제목 수정" style="text-align:left;padding:0;margin:0;background:transparent;border:0;color:inherit;min-width:0">${esc(m.title)}</button>
                        ${dueChangeLbl ? `<span class="wbs-due-change-note" title="${esc(dueChangeLbl)}">${esc(dueChangeLbl)}</span>` : ''}
                        ${m.last_broadcast_at ? `<span class="badge ok tabular-nums" style="flex-shrink:0">${icoSvg('megaphone', 11)} ${m.notified_count || 0}</span>` : ''}
                        <span class="wbs-ms-pct-pill mob-only tabular-nums">${mp.total === 0 ? '할일 없음' : `${mp.pct}%`}</span>
                      </div>
                      ${forecastHtml}
                    </div>
                  </div>
                  <div class="mob-wbs-ms-bar" aria-hidden="true"><span style="width:${mp.total === 0 ? 0 : mp.pct}%"></span></div>
                  <div class="wbs-c-owner tabular-nums" title="${esc(mpLbl)}">${esc(mpLbl)}</div>
                  <div class="wbs-c-dates" style="overflow:hidden;min-width:0">
                    <button type="button" class="wbs-date-pill tabular-nums" data-wbs-open-date="ms:${esc(m.milestone_id)}" title="${esc(dateTitle)}" aria-label="${esc(rowLate ? `${fmtDateRange(m.start_at, m.due_at)}, ${lateLbl}, 눌러서 바꾸기` : `${fmtDateRange(m.start_at, m.due_at)}, 눌러서 바꾸기`)}" style="overflow:hidden;text-overflow:ellipsis;max-width:100%${rowLate ? ';color:var(--red);font-weight:700' : ''}">${fmtDateRange(m.start_at, m.due_at)}</button>
                  </div>
                  <div class="wbs-c-stat">${milestoneHealthBadge(m)}</div>
                  <div class="wbs-c-act" style="gap:3px">
                    <button type="button" class="btn xs cyan" data-wbs-bcast="${esc(m.milestone_id)}" title="받는 쪽과 보낼 글을 확인한 뒤 공지합니다">팀 공지</button>
                    ${m.status === 'cancelled'
                      ? `<button type="button" class="btn xs ghost" data-wbs-ms-restore="${esc(m.milestone_id)}" title="취소한 목표 다시 살리기" aria-label="${esc(m.title)} 다시 살리기">다시 살리기</button>`
                      : `<button type="button" class="btn xs ghost" data-wbs-ms-cancel="${esc(m.milestone_id)}" title="이 목표를 안 하기로 표시" aria-label="${esc(m.title)} 안 하기로">안 하기로</button>`}
                  </div>
                </div>
              `;
            }
            const t = r.data;
            const wbsCtx = [];
            if (t.spec_path || t.spec_url) wbsCtx.push('설계');
            if (t.issue_number) wbsCtx.push(`#${t.issue_number}`);
            if (Number(t.checklist_total || 0) > 0) wbsCtx.push(`✓ ${t.checklist_done || 0}/${t.checklist_total}`);
            if (Number(t.comment_count || 0) > 0) wbsCtx.push(`댓글 ${t.comment_count}`);
            const ownerInfo = fmtWbsTaskOwner(t);
            const ownerHtml = ownerInfo.unassigned
              ? '<span class="muted">맡은 쪽 없음</span>'
              : (ownerInfo.isHuman ? `<span class="badge pt-human-badge">사람</span> ${esc(ownerInfo.label)}` : esc(ownerInfo.label));
            const rowLate = isRowOverdue(r);
            const lateLbl = rowLate ? (wbsFormatDaysLate(t.due_at, nowMs) || '마감 지남') : '';
            const dateTitle = rowLate
              ? `${fmtIsoInput(t.start_at)} ~ ${fmtIsoInput(t.due_at)} · ${lateLbl} (눌러서 바꾸기)`
              : `${fmtIsoInput(t.start_at)} ~ ${fmtIsoInput(t.due_at)} (눌러서 바꾸기)`;
            return `
              <div class="wbs-row ${isSel ? 'selected' : ''}" data-wbs-row="task" data-id="${esc(t.task_id)}" data-task-id="${esc(t.task_id)}" data-ref="task:${esc(t.task_id)}" data-nav-row="task:${esc(t.task_id)}">
                <div class="wbs-c-name" style="padding-left:${pad}px;--wbs-depth:${r.depth}">
                  ${r.depth >= 2 ? '<span class="wbs-indent-guide" aria-hidden="true"></span>' : ''}
                  ${r.hasKids ? `<button type="button" class="btn xs ghost" data-wbs-toggle="T:${esc(t.task_id)}" style="width:18px;padding:0" aria-label="하위 할일 접기 또는 펼치기">${r.collapsed ? '▸' : '▾'}</button>` : (r.depth >= 2 ? '' : '<span style="width:14px;display:inline-block;flex-shrink:0"></span>')}
                  <button type="button" class="wbs-title-txt" data-wbs-open="task:${esc(t.task_id)}" data-wbs-edit="task:${esc(t.task_id)}" title="눌러서 상세 열기 · 더블클릭으로 제목 수정: ${esc(t.title)}" style="text-align:left;padding:0;margin:0;background:transparent;border:0;color:inherit;min-width:0">${esc(t.title)}</button>
                  ${wbsCtx.length ? `<span class="uxi-card-ctx uxi-wbs-ctx">${wbsCtx.map(c => `<span class="uxi-ctx-chip">${esc(c)}</span>`).join('')}</span>` : ''}
                </div>
                <div class="wbs-c-owner" title="${esc(ownerInfo.label)}">${ownerHtml}</div>
                <div class="wbs-c-dates" style="overflow:hidden;min-width:0">
                  <button type="button" class="wbs-date-pill tabular-nums" data-wbs-open-date="task:${esc(t.task_id)}" title="${esc(dateTitle)}" aria-label="${esc(rowLate ? `${fmtDateRange(t.start_at, t.due_at)}, ${lateLbl}, 눌러서 바꾸기` : `${fmtDateRange(t.start_at, t.due_at)}, 눌러서 바꾸기`)}" style="overflow:hidden;text-overflow:ellipsis;max-width:100%${rowLate ? ';color:var(--red);font-weight:700' : ''}">${fmtDateRange(t.start_at, t.due_at)}</button>
                </div>
                <div class="wbs-c-stat"><button type="button" class="cir-inline-pick" data-cir-pick="status" data-task-id="${esc(t.task_id)}" title="눌러서 상태 바꾸기" aria-haspopup="menu">${statusBadge(t.status)}</button></div>
                <div class="wbs-c-act">
                  <span class="wbs-act-desktop" style="display:inline-flex;gap:3px">
                    <button type="button" class="btn xs ghost" data-wbs-move="up:${esc(t.task_id)}" title="위로" aria-label="위로 옮기기">↑</button>
                    <button type="button" class="btn xs ghost" data-wbs-move="dn:${esc(t.task_id)}" title="아래로" aria-label="아래로 옮기기">↓</button>
                    <button type="button" class="btn xs ghost" data-wbs-sub="${esc(t.task_id)}" title="하위 할일 추가" aria-label="하위 할일 추가">+</button>
                  </span>
                  <button type="button" class="mob-wbs-more-btn" data-wbs-row-menu="${esc(t.task_id)}" aria-label="${esc(t.title)} 할일 조작">⋯</button>
                </div>
              </div>
            `;
          }).join('') : ((wbsHasAnyFilter && allProjectTotalItems > 0) ? `
            <div class="empty-state-box" role="status">
              <b>${esc(wbsHasSearch ? `'${wbsSearchQuery}'${wbsSubjectParticle(wbsSearchQuery)} 들어간 목표·할일이 없어요.` : '조건에 맞는 목표·할일이 없어요.')}</b>
              <span>${esc(`목표 ${allProjectMs.length}개 · 할일 ${allProjectTasksCount}개에서 찾았어요.`)}</span>
              <div class="empty-state-acts">
                <button type="button" class="btn sm primary" data-wbs-clear-all="1">검색/필터 지우기</button>
                <button type="button" class="btn sm" data-empty-act="new-task">+ 새 할일</button>
              </div>
            </div>` : renderEmptyCoachingBox({
            title: '아직 등록된 목표와 할일이 없어요',
            hint: '첫 목표를 만들면 일정과 의존성이 여기에 함께 표시돼요.',
            ctaAttr: 'data-empty-act="new-ms"',
            ctaLabel: '+ 새 목표 추가',
            guideTab: 'quickstart'
          }))}
        </div>
        <div class="wbs-splitter" id="wbsSplitter" role="separator" aria-orientation="vertical" aria-label="WBS 목록과 간트 너비 조절 (드래그, 더블클릭 초기화)" title="드래그하여 좌우 영역 크기 조절 (더블클릭 시 46% 초기화)"></div>
        <div class="wbs-right" id="wbsGanttScroll">
          <div class="mob-gantt-bar">
            <div class="mob-gantt-zoom-seg" role="group" aria-label="타임라인 줌">
              <button type="button" data-mob-gzoom="day" class="${state.wbsZoom === 'day' ? 'active' : ''}">일간</button>
              <button type="button" data-mob-gzoom="week" class="${state.wbsZoom === 'week' ? 'active' : ''}">주간</button>
              <button type="button" data-mob-gzoom="all" class="${state.wbsZoom === 'all' ? 'active' : ''}">전체</button>
            </div>
            <button type="button" class="btn sm primary" id="btnMobGanttToday">오늘</button>
          </div>
          <div class="gantt-canvas" style="width:${canvasWidth}px">
            <div class="gantt-ticks">
              ${ticks.join('')}
              ${nowX >= 0 && nowX <= canvasWidth ? `<div class="gantt-now" style="left:${nowX}px"><span class="gantt-now-lbl" style="${nowLblStyle}">오늘</span></div>` : ''}
            </div>
            <div class="gantt-rows" style="height:${Math.max(rows.length * 42, 160)}px">
              ${weekendBands.join('')}
              ${nowX >= 0 && nowX <= canvasWidth ? `<div class="gantt-now" style="left:${nowX}px"></div>` : ''}
              <svg class="gantt-svg" viewBox="0 0 ${canvasWidth} ${Math.max(rows.length * 42, 160)}" preserveAspectRatio="none">
                <defs><marker id="wbsArrow" viewBox="0 0 10 10" refX="8" refY="5" markerWidth="6" markerHeight="6" orient="auto-start-reverse"><path d="M 0 1 L 10 5 L 0 9 z" fill="#0891b2"/></marker></defs>
                ${svgPaths}
              </svg>
              ${rows.map(r => {
                if (r.kind === 'done-toggle') {
                  return '<div class="gantt-row wbs-done-toggle-gantt" aria-hidden="true"></div>';
                }
                const s = r.data.start_at || r.data.created_at || minMs;
                const e = r.data.due_at || (Number(s) + DAY * 2);
                const left = Math.max(0, msToX(s));
                const width = Math.max(20, Math.min(canvasWidth - left, msToX(e) - left));
                const isSel = state.selected && state.selected.id === r.id;
                const overdue = isRowOverdue(r);
                const isCrit = overdue || isRowBlocked(r);
                const cls = r.kind === 'milestone' ? 'ms-bar' : `st-${r.data.status || 'queued'}`;
                const tipTitle = r.data.title || r.id;
                const msProg = r.kind === 'milestone' ? readHubProgress(r.data) : null;
                const taskBarPct = isTaskProgressDoneStatus(r.data.status) ? 100 : r.data.status === 'verified' ? 95 : r.data.status === 'verifying' ? 80 : ['running','accepted','dispatched'].includes(r.data.status || '') ? 50 : ['blocked','failed'].includes(r.data.status || '') ? 35 : 12;
                const tipOwner = r.kind === 'milestone' ? fmtMilestoneProgressLabel(r.data) : fmtWbsTaskOwner(r.data).label;
                const tipDelta = r.kind === 'milestone'
                  ? (() => {
                      const mh = resolveMilestoneHealth(r.data);
                      if (mh.health === 'done') return '끝남';
                      if (mh.health === 'late') return r.data.due_at ? wbsFormatDaysLate(r.data.due_at, nowMs) : '마감 지남';
                      if (mh.health === 'at_risk') return '늦어질 수 있음';
                      const dm = wbsDueMeta(r.data.due_at, nowMs);
                      return dm ? (dm.isLate ? dm.dueBadge : (dm.daysLeft === 0 ? '오늘 마감' : `${dm.daysLeft}일 남음`)) : '마감 없음';
                    })()
                  : (() => {
                      const dm = wbsDueMeta(r.data.due_at, nowMs);
                      if (!dm) return '마감 없음';
                      if (dm.isLate) return dm.dueBadge;
                      return dm.daysLeft === 0 ? '오늘 마감' : `${dm.daysLeft}일 남음`;
                    })();
                const isCritBar = overdue || ['blocked', 'failed'].includes(r.data.status || '');
                const barLabelText = r.kind === 'milestone'
                  ? (msProg.total === 0 ? `${tipTitle} · 할일 없음` : `${tipTitle} (${msProg.pct}%)`)
                  : `${tipTitle} · ${taskBarPct}%`;
                const critBadgeHtml = isCritBar ? '<span class="kdx-crit-badge">막힘·늦음</span>' : '';
                const needsOutsideLbl = width < (wbsEstimateTextPx(barLabelText) + (isCritBar ? 62 : 22));
                const diamondOffset = (r.kind === 'milestone' && r.data.due_at) ? 20 : 6;
                const extLeft = left + width + diamondOffset;
                const availRight = canvasWidth - extLeft - 6;
                const placeOnLeft = needsOutsideLbl && availRight < 56 && left > availRight + 32;
                const extStyle = placeOnLeft
                  ? `position:absolute;left:6px;right:${Math.max(6, canvasWidth - left + 6)}px;top:0;bottom:0;display:flex;align-items:center;justify-content:flex-end;gap:4px;overflow:hidden;pointer-events:none;z-index:4;`
                  : `position:absolute;left:${extLeft}px;right:6px;top:0;bottom:0;display:flex;align-items:center;gap:4px;overflow:hidden;pointer-events:none;z-index:4;`;
                const showExtLbl = needsOutsideLbl && !isMobileViewport();
                return `
                  <div class="gantt-row ${isSel ? 'selected' : ''} ${state.wbsCriticalOnly && !isCrit ? 'gantt-dimmed' : ''}" style="overflow:hidden">
                    <span class="mob-gantt-row-lbl">${esc(truncText(tipTitle, 20))}</span>
                    <div class="gantt-bar ${cls} ${overdue ? 'overdue' : ''} ${isCritBar ? 'kdx-crit-bar' : ''}"
                      data-gantt-kind="${r.kind}" data-gantt-id="${esc(r.id)}"
                      data-start-ms="${Number(s)}" data-end-ms="${Number(e)}"
                      data-tip-title="${esc(tipTitle)}" data-tip-range="${esc(fmtDateRange(s, e))}"
                      data-tip-stat="${esc(wbsStatusLabel(r.data.status || ''))}" data-tip-owner="${esc(tipOwner)}"
                      data-tip-delta="${esc(tipDelta)}"
                      style="left:${left}px;width:${width}px">
                      <div class="kdx-gantt-fill" style="width:${r.kind === 'milestone' ? (msProg.total === 0 ? 0 : msProg.pct) : taskBarPct}%" aria-hidden="true"></div>
                      <div class="gantt-handle left" data-handle="left"></div>
                      ${needsOutsideLbl ? '' : `<span class="kdx-gantt-lbl">${critBadgeHtml}${esc(barLabelText)}</span>`}
                      <div class="gantt-handle right" data-handle="right"></div>
                    </div>
                    ${showExtLbl ? `<div class="kdx-gantt-lbl-ext" style="${extStyle}"><span style="display:inline-flex;align-items:center;gap:4px;max-width:100%;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;font:600 10.5px var(--sans);color:${isCritBar ? 'var(--red)' : 'var(--text)'};background:var(--surface-2);padding:1px 4px;border-radius:3px">${isCritBar ? '<span style="color:var(--red);font-weight:800;font-size:9.5px;flex-shrink:0">막힘·늦음</span>' : ''}<span style="overflow:hidden;text-overflow:ellipsis;white-space:nowrap">${esc(barLabelText)}</span></span></div>` : ''}
                    ${r.kind === 'milestone' && r.data.due_at ? `<div class="gantt-diamond" style="left:${Math.min(canvasWidth - 10, msToX(r.data.due_at) + 6)}px" title="목표 마감 (${esc(fmtDate(r.data.due_at))})"></div>` : ''}
                  </div>
                `;
              }).join('')}
            </div>
          </div>
        </div>
      </div>
    `;

    // 이벤트 바인딩
    // WT-03: 표시 ▾ 메뉴는 문서 어디를 클릭해도 열려 있으면 닫힌다 (1회만 바인딩)
    if (!state._wbsOptsMenuWired) {
      state._wbsOptsMenuWired = true;
      document.addEventListener('click', ev => {
        document.querySelectorAll('details.wbs-opts-menu[open]').forEach(m => {
          if (!m.contains(ev.target)) m.removeAttribute('open');
        });
      });
    }
    el.querySelectorAll('[data-wbs-cal-clear-all]').forEach(b => b.addEventListener('click', () => {
      wbsClearSearchInputUi();
      state.milestoneId = '';
      if (typeof syncUrlHashState === 'function') syncUrlHashState({ mode: 'replace' });
      renderWbsCalendarView(el);
    }));
    el.querySelectorAll('#mobWbsSegSwitch button').forEach(b => b.addEventListener('click', () => {
      const seg = b.dataset.mobWbsSeg;
      const changed = state.mobWbsPane !== seg || (seg === 'calendar' && state.wbsViewMode !== 'calendar') || (seg !== 'calendar' && state.wbsViewMode === 'calendar');
      if (seg === 'calendar') {
        state.wbsViewMode = 'calendar';
        state.mobWbsPane = 'calendar';
        renderWbsView(el);
        if (changed) el.scrollTop = 0;
        return;
      }
      state.wbsViewMode = 'gantt';
      state.mobWbsPane = seg;
      if (seg === 'timeline' && state.wbsZoom === 'all') state.wbsZoom = 'week';
      renderWbsView(el);
      if (changed) el.scrollTop = 0;
      if (seg === 'timeline') {
        requestAnimationFrame(() => {
          const sc = el.querySelector('#wbsGanttScroll');
          if (sc) sc.scrollTo({ left: Math.max(0, nowX - sc.clientWidth / 2), behavior: 'smooth' });
        });
      }
    }));
    el.querySelectorAll('[data-mob-gzoom]').forEach(b => b.addEventListener('click', () => {
      state.wbsZoom = b.dataset.mobGzoom;
      renderWbsView(el);
    }));
    el.querySelector('#btnMobGanttToday')?.addEventListener('click', () => {
      const sc = el.querySelector('#wbsGanttScroll');
      if (sc) sc.scrollTo({ left: Math.max(0, nowX - sc.clientWidth / 2), behavior: 'smooth' });
    });
    el.querySelector('#btnWbsQfClear')?.addEventListener('click', () => {
      state.wbsQuickFilter = 'all';
      renderWbsView(el);
    });
    el.querySelectorAll('[data-wbs-row-menu]').forEach(b => b.addEventListener('click', e => {
      e.stopPropagation();
      const tid = b.dataset.wbsRowMenu;
      const t = findWbsTask(tid);
      if (!t) return;
      const menuHtml = `
        <div style="font-size:13px;color:var(--soft);padding-bottom:4px"><b>${esc(t.title)}</b></div>
        <button type="button" class="mob-sheet-row" data-wbs-act="up"><span><b>↑ 위로 옮기기</b><br><small>표시 순서를 한 칸 위로 올립니다</small></span></button>
        <button type="button" class="mob-sheet-row" data-wbs-act="dn"><span><b>↓ 아래로 옮기기</b><br><small>표시 순서를 한 칸 아래로 내립니다</small></span></button>
        <button type="button" class="mob-sheet-row" data-wbs-act="sub"><span><b>+ 하위 할일 추가</b><br><small>이 할일 아래에 새 할일을 만듭니다</small></span></button>
        <button type="button" class="mob-sheet-row" data-wbs-act="insp"><span><b>상세 열기</b><br><small>일정·담당·상태를 자세히 바꿉니다</small></span></button>
      `;
      openMobActionSheet('할일 조작', menuHtml, '', sheetBody => {
        sheetBody.querySelectorAll('[data-wbs-act]').forEach(btn => btn.addEventListener('click', async () => {
          const act = btn.dataset.wbsAct;
          closeMobActionSheet();
          if (act === 'up' || act === 'dn') {
            await wbsMoveTaskStep(tid, act);
          } else if (act === 'sub') {
            openAddTaskModal(tid);
          } else if (act === 'insp') {
            openRef({ kind: 'task', id: tid });
          }
        }));
      });
    }));
    el.querySelectorAll('#wbsModeSwitch button[data-wbsmode]').forEach(b => b.addEventListener('click', () => {
      state.wbsViewMode = b.dataset.wbsmode;
      state.mobWbsPane = b.dataset.wbsmode === 'calendar' ? 'calendar' : (state.mobWbsPane === 'timeline' ? 'timeline' : 'tree');
      renderWbsView(el);
    }));
    el.querySelector('#btnWbsAddMs').addEventListener('click', openAddMilestoneModal);
    el.querySelector('#btnWbsAddTask').addEventListener('click', () => openAddTaskModal(null));
    el.querySelectorAll('#wbsZoomSwitch button').forEach(b => b.addEventListener('click', () => {
      state.wbsZoom = b.dataset.zoom;
      renderWbsView(el);
    }));
    el.querySelector('#btnWbsToday').addEventListener('click', () => {
      const sc = el.querySelector('#wbsGanttScroll');
      if (sc) sc.scrollTo({ left: Math.max(0, nowX - sc.clientWidth / 2), behavior: 'smooth' });
    });
    el.querySelector('#btnWbsExpandAll')?.addEventListener('click', () => {
      state.wbsCollapsed.clear();
      renderWbsView(el);
    });
    el.querySelector('#btnWbsCollapseAll')?.addEventListener('click', () => {
      msList.forEach(m => state.wbsCollapsed.add(`M:${m.milestone_id}`));
      renderWbsView(el);
    });
    el.querySelector('#btnWbsCritOnly')?.addEventListener('click', () => {
      state.wbsCriticalOnly = !state.wbsCriticalOnly;
      renderWbsView(el);
    });
    el.querySelector('#btnWbsCurveToggle')?.addEventListener('click', () => {
      state.wbsCurveMode = state.wbsCurveMode === 'ortho' ? 'curve' : 'ortho';
      renderWbsView(el);
    });
    el.querySelectorAll('[data-wbs-forecast-filter]').forEach(b => b.addEventListener('click', e => {
      e.preventDefault();
      e.stopPropagation();
      const filterKind = b.dataset.wbsForecastFilter;
      const mid = b.dataset.wbsForecastMs || '';
      if (mid) state.milestoneId = mid;
      state.wbsQuickFilter = filterKind === 'blocked' ? 'blocked' : 'overdue';
      if (typeof syncUrlHashState === 'function') syncUrlHashState({ mode: 'replace' });
      renderWbsView(el);
    }));
    el.querySelectorAll('[data-wbs-qf]').forEach(b => b.addEventListener('click', () => {
      state.wbsQuickFilter = b.dataset.wbsQf;
      renderWbsView(el);
    }));

    // R04-06: 간트 바 호버 리치 툴팁
    const ensureTip = () => {
      let t = document.getElementById('ganttRichTip');
      if (!t) { t = document.createElement('div'); t.id = 'ganttRichTip'; t.className = 'gantt-rich-tip'; t.hidden = true; document.body.appendChild(t); }
      return t;
    };
    el.querySelectorAll('.gantt-bar').forEach(bar => {
      bar.addEventListener('mouseenter', ev => {
        const tip = ensureTip();
        tip.innerHTML = `<b>${esc(bar.dataset.tipTitle || bar.dataset.ganttId)}</b><div class="gt-meta"><span>${esc(bar.dataset.tipRange)}</span><span>${esc(bar.dataset.tipDelta)}</span></div><div class="gt-meta"><span>상태: ${esc(bar.dataset.tipStat)}</span><span>${esc(bar.dataset.tipOwner)}</span></div>`;
        tip.hidden = false;
        tip.style.left = `${Math.min(window.innerWidth - 310, ev.clientX + 14)}px`;
        tip.style.top = `${Math.min(window.innerHeight - 100, ev.clientY + 14)}px`;
      });
      bar.addEventListener('mousemove', ev => {
        const tip = document.getElementById('ganttRichTip');
        if (tip && !tip.hidden) {
          tip.style.left = `${Math.min(window.innerWidth - 310, ev.clientX + 14)}px`;
          tip.style.top = `${Math.min(window.innerHeight - 100, ev.clientY + 14)}px`;
        }
      });
      bar.addEventListener('mouseleave', () => {
        const tip = document.getElementById('ganttRichTip');
        if (tip) tip.hidden = true;
      });
    });

    // R04-10: Shift+휠 및 배경 드래그 가로 패닝 (AbortController로 리스너 누수 차단)
    if (state._wbsPanAbort) { try { state._wbsPanAbort.abort(); } catch {} }
    state._wbsPanAbort = new AbortController();
    const panSig = state._wbsPanAbort.signal;
    const ganttScrollEl = el.querySelector('#wbsGanttScroll');
    if (ganttScrollEl) {
      ganttScrollEl.addEventListener('wheel', ev => {
        if (ev.shiftKey && Math.abs(ev.deltaY) > 0) {
          ev.preventDefault();
          ganttScrollEl.scrollLeft += ev.deltaY;
        }
      }, { passive: false });
      let panActive = false, panX = 0, panLeft = 0;
      ganttScrollEl.addEventListener('mousedown', ev => {
        if (ev.target.closest('.gantt-bar, button')) return;
        panActive = true; panX = ev.clientX; panLeft = ganttScrollEl.scrollLeft;
        ganttScrollEl.classList.add('panning');
      });
      window.addEventListener('mousemove', ev => {
        if (!panActive) return;
        ganttScrollEl.scrollLeft = panLeft - (ev.clientX - panX);
      }, { signal: panSig });
      window.addEventListener('mouseup', () => {
        if (!panActive) return;
        panActive = false; ganttScrollEl.classList.remove('panning');
      }, { signal: panSig });
    }
    el.querySelectorAll('[data-wbs-done-toggle]').forEach(b => b.addEventListener('click', e => {
      e.preventDefault();
      e.stopPropagation();
      const mid = String(b.dataset.wbsDoneToggle || '');
      if (!mid) return;
      state.wbsDoneExpanded = state.wbsDoneExpanded || new Set();
      if (state.wbsDoneExpanded.has(mid)) state.wbsDoneExpanded.delete(mid);
      else state.wbsDoneExpanded.add(mid);
      renderWbsView(el);
    }));
    el.querySelectorAll('[data-wbs-clear-all]').forEach(b => b.addEventListener('click', () => {
      wbsClearSearchInputUi();
      state.wbsQuickFilter = 'all';
      state.milestoneId = '';
      if (typeof syncUrlHashState === 'function') syncUrlHashState({ mode: 'replace' });
      renderWbsView(el);
    }));
    el.querySelectorAll('[data-wbs-open]').forEach(btn => btn.addEventListener('click', e => {
      e.preventDefault();
      e.stopPropagation();
      const [kind, id] = String(btn.dataset.wbsOpen || '').split(':');
      if (!id) return;
      openRef({ kind: kind === 'ms' ? 'milestone' : 'task', id });
    }));
    el.querySelectorAll('[data-wbs-toggle]').forEach(b => b.addEventListener('click', e => {
      e.stopPropagation();
      const k = b.dataset.wbsToggle;
      if (state.wbsCollapsed.has(k)) state.wbsCollapsed.delete(k);
      else state.wbsCollapsed.add(k);
      renderWbsView(el);
    }));
    el.querySelectorAll('[data-wbs-row]').forEach(row => row.addEventListener('click', e => {
      if (e.target.closest('button,input')) return;
      const kind = row.dataset.wbsRow;
      const id = row.dataset.id;
      if (!id) return;
      e.preventDefault();
      if (kind === 'ms') {
        openRef({ kind: 'milestone', id });
      } else {
        openRef({ kind: 'task', id });
      }
    }));
    // 더블클릭 인라인 제목 편집
    el.querySelectorAll('[data-wbs-edit]').forEach(span => span.addEventListener('dblclick', e => {
      e.stopPropagation();
      const [kind, id] = span.dataset.wbsEdit.split(':');
      const oldTitle = span.textContent;
      const inp = document.createElement('input');
      inp.className = 'wbs-inline-edit';
      inp.value = oldTitle;
      span.replaceWith(inp);
      inp.focus();
      const commit = async () => {
        const v = inp.value.trim();
        if (v && v !== oldTitle) {
          try {
            const r = await api(`/api/${kind === 'ms' ? 'milestones' : 'tasks'}/${encodeURIComponent(id)}`, {
              method: 'PATCH', body: JSON.stringify({ title: v })
            });
            toast('제목이 수정되었습니다.', 'ok', undoToastAction(r?._undoEntryId));
            await refreshAll();
          } catch (err) { toast(err.message, 'err'); renderWbsView(el); }
        } else {
          renderWbsView(el);
        }
      };
      inp.addEventListener('blur', commit);
      inp.addEventListener('keydown', ev => {
        const ime = (typeof isImeComposing === "function") ? isImeComposing(ev) : Boolean(ev && (ev.isComposing || ev.keyCode === 229 || ev.which === 229));
        if (ime) return;
        if (ev.key === 'Enter') inp.blur();
        if (ev.key === 'Escape') renderWbsView(el);
      });
    }));
    // 컴팩트 날짜 클릭 → 인스펙터 날짜 입력 포커스
    el.querySelectorAll('[data-wbs-open-date]').forEach(btn => btn.addEventListener('click', async e => {
      e.preventDefault();
      e.stopPropagation();
      const [kind, id] = btn.dataset.wbsOpenDate.split(':');
      if (kind === 'ms') {
        await openRef({ kind: 'milestone', id });
        document.getElementById('imStart')?.focus();
      } else {
        await openRef({ kind: 'task', id });
        document.getElementById('itStart')?.focus();
      }
    }));
    // 전파 / 순서이동 / 하위작업
    el.querySelectorAll('[data-wbs-bcast]').forEach(b => b.addEventListener('click', async e => {
      e.stopPropagation();
      await broadcastMilestone(b.dataset.wbsBcast);
    }));
    el.querySelectorAll('[data-wbs-ms-cancel]').forEach(b => b.addEventListener('click', e => {
      e.stopPropagation();
      const mid = b.dataset.wbsMsCancel;
      const m = msList.find(x => x && x.milestone_id === mid);
      if (m) openCancelMilestoneModal(m);
    }));
    el.querySelectorAll('[data-wbs-ms-restore]').forEach(b => b.addEventListener('click', async e => {
      e.stopPropagation();
      const mid = b.dataset.wbsMsRestore;
      try {
        await api(`/api/milestones/${encodeURIComponent(mid)}`, {
          method: 'PATCH',
          body: JSON.stringify({ status: 'active' })
        });
        toast('목표를 다시 살렸어요.', 'ok');
        await refreshAll();
      } catch (err) { toast(err.message || '다시 살리지 못했어요.', 'err'); }
    }));
    el.querySelectorAll('[data-wbs-move]').forEach(b => b.addEventListener('click', async e => {
      e.stopPropagation();
      const [dir, id] = b.dataset.wbsMove.split(':');
      await wbsMoveTaskStep(id, dir);
    }));
    el.querySelectorAll('[data-wbs-sub]').forEach(b => b.addEventListener('click', e => {
      e.stopPropagation();
      openAddTaskModal(b.dataset.wbsSub);
    }));

    // 간트 막대 Pointer Drag & Resize
    el.querySelectorAll('.gantt-bar').forEach(bar => {
      bar.addEventListener('pointerdown', ev => {
        ev.preventDefault();
        const handle = ev.target.dataset.handle || 'move';
        const startX = ev.clientX;
        const origLeft = parseFloat(bar.style.left);
        const origWidth = parseFloat(bar.style.width);
        const origStartMs = Number(bar.dataset.startMs);
        const origEndMs = Number(bar.dataset.endMs);
        const msPerPx = totalMs / canvasWidth;
        let moved = false;

        bar.setPointerCapture(ev.pointerId);
        const onMove = mv => {
          const dx = mv.clientX - startX;
          if (Math.abs(dx) > 3) moved = true;
          if (handle === 'move') {
            bar.style.left = `${Math.max(0, origLeft + dx)}px`;
          } else if (handle === 'left') {
            const nl = Math.max(0, Math.min(origLeft + origWidth - 20, origLeft + dx));
            bar.style.left = `${nl}px`;
            bar.style.width = `${origWidth - (nl - origLeft)}px`;
          } else if (handle === 'right') {
            bar.style.width = `${Math.max(20, origWidth + dx)}px`;
          }
        };
        const onCancel = () => {
          bar.removeEventListener('pointermove', onMove);
          bar.removeEventListener('pointerup', onUp);
          bar.removeEventListener('pointercancel', onCancel);
          bar.style.left = `${origLeft}px`;
          bar.style.width = `${origWidth}px`;
        };
        const onUp = async up => {
          bar.removeEventListener('pointermove', onMove);
          bar.removeEventListener('pointerup', onUp);
          bar.removeEventListener('pointercancel', onCancel);
          const dx = up.clientX - startX;
          if (!moved) {
            const kind = bar.dataset.ganttKind;
            const id = bar.dataset.ganttId;
            if (id) {
              if (kind === 'milestone') openRef({ kind: 'milestone', id });
              else openRef({ kind: 'task', id });
            }
            return;
          }
          const dMs = Math.round(dx * msPerPx);
          let newStart = origStartMs;
          let newEnd = origEndMs;
          if (handle === 'move') { newStart += dMs; newEnd += dMs; }
          else if (handle === 'left') { newStart = Math.min(origEndMs - 3600000, origStartMs + dMs); }
          else if (handle === 'right') { newEnd = Math.max(origStartMs + 3600000, origEndMs + dMs); }

          const kind = bar.dataset.ganttKind;
          const id = bar.dataset.ganttId;
          try {
            const r = await api(`/api/${kind === 'milestone' ? 'milestones' : 'tasks'}/${encodeURIComponent(id)}`, {
              method: 'PATCH', body: JSON.stringify({ start_at: newStart, due_at: newEnd })
            });
            toast('간트 일정이 저장되었습니다.', 'ok', undoToastAction(r?._undoEntryId));
            await refreshAll();
          } catch (err) { toast(err.message, 'err'); renderWbsView(el); }
        };
        bar.addEventListener('pointermove', onMove);
        bar.addEventListener('pointerup', onUp);
        bar.addEventListener('pointercancel', onCancel);
      });
    });
    // UXP-01: WBS 좌우 스플리터 & 항목별 컬럼 드래그 리사이즈
    const wbsWrapEl = el.querySelector('#wbsSplitWrap');
    const wbsSplitEl = el.querySelector('#wbsSplitter');
    if (wbsWrapEl && wbsSplitEl) {
      wbsSplitEl.addEventListener('pointerdown', ev => {
        if (isMobileViewport()) return;
        ev.preventDefault();
        wbsSplitEl.classList.add('dragging');
        try { wbsSplitEl.setPointerCapture(ev.pointerId); } catch {}
        const rect = wbsWrapEl.getBoundingClientRect();
        let done = false;
        const onMove = mv => {
          if (mv.pointerId !== ev.pointerId) return;
          const pct = Math.max(26, Math.min(74, Math.round(((mv.clientX - rect.left) / Math.max(1, rect.width)) * 100)));
          wbsWrapEl.style.setProperty('--wbs-split', `${pct}%`);
        };
        const cleanup = () => {
          if (done) return;
          done = true;
          window.removeEventListener('pointermove', onMove);
          window.removeEventListener('pointerup', onUp);
          window.removeEventListener('pointercancel', onCancel);
          wbsSplitEl.removeEventListener('lostpointercapture', onLostCapture);
          wbsSplitEl.classList.remove('dragging');
        };
        const finish = () => {
          if (done) return;
          cleanup();
          const cur = parseFloat(wbsWrapEl.style.getPropertyValue('--wbs-split')) || 46;
          try { localStorage.setItem('pt.wbs.splitPct', String(Math.round(cur))); } catch {}
        };
        const onUp = up => {
          if (up.pointerId !== ev.pointerId) return;
          finish();
        };
        const onCancel = cancelEv => {
          if (cancelEv.pointerId !== ev.pointerId) return;
          cleanup();
        };
        const onLostCapture = lostEv => {
          if (lostEv.pointerId !== undefined && lostEv.pointerId !== ev.pointerId) return;
          cleanup();
        };
        window.addEventListener('pointermove', onMove);
        window.addEventListener('pointerup', onUp);
        window.addEventListener('pointercancel', onCancel);
        wbsSplitEl.addEventListener('lostpointercapture', onLostCapture);
      });
      wbsSplitEl.addEventListener('dblclick', () => {
        wbsWrapEl.style.setProperty('--wbs-split', '46%');
        try { localStorage.removeItem('pt.wbs.splitPct'); } catch {}
        toast('WBS 좌우 비율을 기본값(46%)으로 초기화했습니다.', 'info');
      });
      const colBounds = { name: [110, 680, 165], owner: [44, 220, 64], dates: [60, 220, 78], stat: [44, 160, 52], act: [44, 180, 54] };
      wbsWrapEl.querySelectorAll('[data-wbs-col-resize]').forEach(hdl => {
        const key = hdl.dataset.wbsColResize;
        const dir = hdl.dataset.wbsColEdge === 'left' ? -1 : 1;
        const [minW, maxW, defW] = colBounds[key] || [48, 260, 80];
        hdl.addEventListener('pointerdown', ev => {
          if (isMobileViewport()) return;
          ev.preventDefault();
          ev.stopPropagation();
          hdl.classList.add('dragging');
          const prevBodyCursor = document.body.style.cursor;
          document.body.style.cursor = 'col-resize';
          try { hdl.setPointerCapture(ev.pointerId); } catch {}
          const cell = hdl.parentElement;
          const startX = ev.clientX;
          const origW = cell ? cell.getBoundingClientRect().width : defW;
          wbsWrapEl.classList.add('wbs-col-custom');
          let done = false;
          const onMove = mv => {
            if (mv.pointerId !== ev.pointerId) return;
            const nw = Math.max(minW, Math.min(maxW, Math.round(origW + dir * (mv.clientX - startX))));
            wbsWrapEl.style.setProperty(`--wbs-col-${key}`, `${nw}px`);
          };
          const cleanup = () => {
            if (done) return;
            done = true;
            window.removeEventListener('pointermove', onMove);
            window.removeEventListener('pointerup', onUp);
            window.removeEventListener('pointercancel', onCancel);
            hdl.removeEventListener('lostpointercapture', onLostCapture);
            hdl.classList.remove('dragging');
            document.body.style.cursor = prevBodyCursor;
          };
          const finish = () => {
            if (done) return;
            cleanup();
            const curW = parseInt(wbsWrapEl.style.getPropertyValue(`--wbs-col-${key}`), 10) || defW;
            try {
              const map = readWbsColMap();
              delete map.name;
              map[key] = curW;
              localStorage.setItem('pt.wbs.colWidths', JSON.stringify(map));
            } catch {}
          };
          const onUp = up => {
            if (up.pointerId !== ev.pointerId) return;
            finish();
          };
          const onCancel = cancelEv => {
            if (cancelEv.pointerId !== ev.pointerId) return;
            cleanup();
          };
          const onLostCapture = lostEv => {
            if (lostEv.pointerId !== undefined && lostEv.pointerId !== ev.pointerId) return;
            cleanup();
          };
          window.addEventListener('pointermove', onMove);
          window.addEventListener('pointerup', onUp);
          window.addEventListener('pointercancel', onCancel);
          hdl.addEventListener('lostpointercapture', onLostCapture);
        });
        hdl.addEventListener('dblclick', ev => {
          ev.stopPropagation();
          wbsWrapEl.style.setProperty(`--wbs-col-${key}`, `${defW}px`);
          if (key === 'name') wbsWrapEl.classList.remove('wbs-col-name-custom');
          try {
            const map = readWbsColMap();
            delete map.name;
            delete map[key];
            if (!Object.keys(map).length) wbsWrapEl.classList.remove('wbs-col-custom');
            localStorage.setItem('pt.wbs.colWidths', JSON.stringify(map));
          } catch {}
          toast('항목 너비를 기본값으로 초기화했습니다.', 'info');
        });
      });
    }
    }, { resetTop: changedPane });
  }

  function findWbsTask(taskId) {
    const wbs = state.wbs || {};
    const searchTree = list => {
      for (const t of (list || [])) {
        if (t.task_id === taskId) return t;
        if (Array.isArray(t.children) && t.children.length) {
          const hit = searchTree(t.children);
          if (hit) return hit;
        }
      }
      return null;
    };
    for (const m of (wbs.milestones || [])) {
      const f = searchTree(m.tasks || []);
      if (f) return f;
    }
    return searchTree(wbs.unscheduled_tasks) || state.tasks.find(t => t.task_id === taskId);
  }

  function renderWbsCalendarView(el) {
    renderPreservingScroll(el, () => {
    const wbs = state.wbs || { milestones: [], unscheduled_tasks: [] };
    const activeMsId = getActiveWbsMilestoneFilter();
    const msList = activeMsId
      ? (wbs.milestones || []).filter(m => String(m.milestone_id || '') === activeMsId)
      : (wbs.milestones || []);
    const allTasks = [];
    const seenT = new Set();
    const collectTasks = list => {
      (list || []).forEach(t => {
        if (!seenT.has(t.task_id)) { seenT.add(t.task_id); allTasks.push(t); }
        if (Array.isArray(t.children)) collectTasks(t.children);
      });
    };
    msList.forEach(m => collectTasks(m.tasks || []));
    const unscheduled = activeMsId
      ? (wbs.unscheduled_tasks || []).filter(t => String(t.milestone_id || '') === activeMsId)
      : (wbs.unscheduled_tasks || []);
    collectTasks(unscheduled);
    const filteredTasks = allTasks.filter(t => matchSearch(t.task_id, t.title, t.area_name, t.assignee_id));

    const cur = new Date(state.calCursorMs || Date.now());
    const year = cur.getFullYear();
    const month = cur.getMonth();
    const todayStr = fmtIsoInput(Date.now());
    if (!state.mobCalSelectedDate) state.mobCalSelectedDate = todayStr;
    const DAY = 86400000;

    // 월요일 시작 그리드 범위 계산
    let gridStart, cellCount, headerLabel;
    if (state.calMode === 'week') {
      const dow = (cur.getDay() + 6) % 7; // 0=Mon..6=Sun
      gridStart = new Date(year, month, cur.getDate() - dow);
      cellCount = 7;
      const gridEnd = new Date(gridStart.getTime() + 6 * DAY);
      headerLabel = `${gridStart.getFullYear()}년 ${gridStart.getMonth() + 1}월 ${gridStart.getDate()}일 ~ ${gridEnd.getMonth() + 1}월 ${gridEnd.getDate()}일`;
    } else {
      const firstOfMonth = new Date(year, month, 1);
      const startDow = (firstOfMonth.getDay() + 6) % 7;
      gridStart = new Date(year, month, 1 - startDow);
      cellCount = 35;
      const lastDayCheck = new Date(gridStart.getTime() + 34 * DAY);
      if (lastDayCheck.getMonth() === month && new Date(year, month + 1, 0).getDate() > lastDayCheck.getDate()) {
        cellCount = 42;
      }
      headerLabel = `${year}년 ${month + 1}월`;
    }

    const cells = [];
    for (let i = 0; i < cellCount; i++) {
      const d = new Date(gridStart.getTime() + i * DAY);
      d.setHours(0, 0, 0, 0);
      const dStart = d.getTime();
      const dEnd = dStart + DAY - 1;
      const iso = `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, '0')}-${String(d.getDate()).padStart(2, '0')}`;
      const isToday = iso === todayStr;
      const isOther = state.calMode === 'month' && d.getMonth() !== month;

      // 해당 날짜 마감 마일스톤
      const dayMs = msList.filter(m => m.due_at && fmtIsoInput(m.due_at) === iso);
      // 해당 날짜에 걸치는 과제들
      const dayTasks = filteredTasks.filter(t => {
        const s = Number(t.start_at || t.created_at || 0);
        const e = Number(t.due_at || s);
        if (!s && !e) return false;
        const sDay = new Date(s); sDay.setHours(0, 0, 0, 0);
        const eDay = new Date(e); eDay.setHours(23, 59, 59, 999);
        return dStart <= eDay.getTime() && dEnd >= sDay.getTime();
      });

      const isMobSel = state.mobCalSelectedDate === iso;
      const dotList = [
        ...dayMs.slice(0, 2).map(() => '<span class="cal-mob-dot ms"></span>'),
        ...dayTasks.slice(0, 3).map(t => `<span class="cal-mob-dot ${isTaskProgressDoneStatus(t.status) ? 'done' : (t.status === 'blocked' || t.status === 'failed' ? 'blocked' : '')}"></span>`)
      ].slice(0, 4).join('');
      const totalDayCnt = dayMs.length + dayTasks.length;

      cells.push(`
        <div class="cal-cell ${isOther ? 'other-month' : ''} ${isToday ? 'is-today' : ''} ${isMobSel ? 'mob-cal-selected' : ''}" data-cal-date="${iso}">
          <div class="cal-day-head">
            <span class="cal-day-num ${isToday ? 'today' : ''}">${d.getDate()}</span>
            ${dayTasks.length ? `<span class="mono muted cal-day-cnt" style="font-size:9px">${dayTasks.length}건</span>` : ''}
          </div>
          <div class="cal-mob-dots mob-only">
            ${dotList}
            ${totalDayCnt > 3 ? `<span class="cal-mob-cnt">+${totalDayCnt - 3}</span>` : ''}
          </div>
          ${dayMs.map(m => {
            const dm = wbsDueMeta(m.due_at);
            const dLbl = dm ? (dm.isLate ? dm.dueBadge : (dm.daysLeft === 0 ? '오늘 마감' : `${dm.daysLeft}일 남음`)) : '';
            return `<div class="cal-ms-flag" draggable="true" data-cal-ms="${esc(m.milestone_id)}" title="${esc(m.title)}">◆ ${esc(truncText(m.title, 14))}${dLbl ? ` · ${dLbl}` : ''}</div>`;
          }).join('')}
          ${dayTasks.slice(0, state.calMode === 'week' ? 8 : 3).map(t => {
            const isSel = state.selected?.id === t.task_id;
            return `
              <div class="cal-bar st-${esc(t.status || 'queued')} ${isSel ? 'selected' : ''}" draggable="true" data-cal-task="${esc(t.task_id)}" title="${esc(t.title)}">
                <span class="cal-bar-lbl">${esc(t.title)}</span>
                <span class="cal-bar-shift">
                  <button type="button" class="cal-shift-btn" data-shift-task="${esc(t.task_id)}" data-delta="-1" title="-1일">◀</button>
                  <button type="button" class="cal-shift-btn" data-shift-task="${esc(t.task_id)}" data-delta="1" title="+1일">▶</button>
                </span>
              </div>
            `;
          }).join('')}
          ${dayTasks.length > (state.calMode === 'week' ? 8 : 3) ? `<button type="button" class="cal-more-btn" data-cal-more="${iso}">+${dayTasks.length - (state.calMode === 'week' ? 8 : 3)} 더보기</button>` : ''}
        </div>
      `);
    }

    // R04-08: 모바일 선택일 아젠다 리스트 데이터
    const selIso = state.mobCalSelectedDate || todayStr;
    const selDayStart = parseIsoDateMs(selIso, false) || Date.now();
    const selDayEnd = parseIsoDateMs(selIso, true) || selDayStart + DAY - 1;
    const agendaMs = msList.filter(m => m.due_at && fmtIsoInput(m.due_at) === selIso);
    const agendaTasks = filteredTasks.filter(t => {
      const s = Number(t.start_at || t.created_at || 0);
      const en = Number(t.due_at || s);
      if (!s && !en) return false;
      const sDay = new Date(s); sDay.setHours(0, 0, 0, 0);
      const eDay = new Date(en); eDay.setHours(23, 59, 59, 999);
      return selDayStart <= eDay.getTime() && selDayEnd >= sDay.getTime();
    });

    el.innerHTML = `
      <div class="mob-wbs-seg" id="mobWbsSegSwitch" role="group" aria-label="모바일 WBS 보기 전환">
        <button type="button" data-mob-wbs-seg="tree" aria-pressed="false">트리</button>
        <button type="button" data-mob-wbs-seg="timeline" aria-pressed="false">타임라인</button>
        <button type="button" data-mob-wbs-seg="calendar" class="active" aria-pressed="true">캘린더</button>
      </div>
      <div class="toolbar cal-toolbar-mob">
        <div class="toolbar-left mob-scroll-strip">
          <div class="seg-pill work-view-seg" id="wbsModeSwitch" role="group" aria-label="목표·일정 보기 방식 전환">
            <button type="button" data-wbsmode="gantt" aria-pressed="false">WBS·간트</button>
            <button type="button" data-wbsmode="calendar" class="active" aria-pressed="true">캘린더</button>
          </div>
          <div class="seg-pill" id="calModeSwitch">
            <button type="button" data-calmode="month" class="${state.calMode === 'month' ? 'active' : ''}">월간</button>
            <button type="button" data-calmode="week" class="${state.calMode === 'week' ? 'active' : ''}">주간</button>
          </div>
          <div class="cal-nav-group" style="display:inline-flex;align-items:center;gap:4px">
            <button class="btn sm" id="btnCalPrev" aria-label="이전 기간">&lt;</button>
            <b class="cal-month-lbl" style="font-size:13px;margin:0 4px">${esc(headerLabel)}</b>
            <button class="btn sm" id="btnCalNext" aria-label="다음 기간">&gt;</button>
          </div>
          <button class="btn sm" id="btnCalToday">오늘</button>
        </div>
        <div class="toolbar-right mob-hide-kbd">
          <span class="muted" style="font-size:11px">빈 날짜 클릭: 빠른 추가 · 드래그/◀▶: 일정 이동</span>
        </div>
      </div>

      ${(msList.length === 0 && filteredTasks.length === 0) ? ((String(state.search || '').trim() && allTasks.length > 0) ? `
        <div class="empty-state-box" role="status">
          <b>${esc(`'${String(state.search || '').trim()}'${wbsSubjectParticle(state.search)} 들어간 일정이 없어요.`)}</b>
          <span>${esc(`할일 ${allTasks.filter(wbsIsCountableTask).length}개에서 찾았어요.`)}</span>
          <div class="empty-state-acts">
            <button type="button" class="btn sm primary" data-wbs-cal-clear-all="1">검색/필터 지우기</button>
            <button type="button" class="btn sm" data-empty-act="new-task">+ 새 할일</button>
          </div>
        </div>` : renderEmptyCoachingBox({
        title: '캘린더에 표시할 일정이 없어요',
        hint: '목표를 추가하거나 빈 날짜 칸을 눌러 첫 일정을 만들어 보세요.',
        ctaAttr: 'data-empty-act="new-ms"',
        ctaLabel: '+ 새 목표 추가',
        guideTab: 'quickstart'
      })) : ''}

      <div class="cal-wrap">
        <div class="cal-dow-row">
          ${['월', '화', '수', '목', '금', '토', '일'].map(d => `<div class="cal-dow">${d}</div>`).join('')}
        </div>
        <div class="cal-grid">${cells.join('')}</div>
      </div>

      <section class="mob-cal-agenda" id="mobCalAgenda" aria-label="선택한 날짜 일정 목록">
        <div class="mob-cal-agenda-head">
          <b class="mono">${esc(selIso)} 일정 (${agendaMs.length + agendaTasks.length}건)</b>
          <button type="button" class="btn sm primary" id="btnMobCalAgendaAdd">+ 일정 추가</button>
        </div>
        ${agendaMs.map(m => `
          <div class="mob-cal-agenda-item" data-agenda-ms="${esc(m.milestone_id)}" role="button" tabindex="0">
            <div style="min-width:0;flex:1">
              <div style="display:flex;align-items:center;gap:6px"><span class="badge warn">◆ 목표</span><b style="overflow:hidden;text-overflow:ellipsis;white-space:nowrap">${esc(m.title)}</b></div>
              <div class="mono muted tabular-nums" style="font-size:11px">${(() => { const mp = readHubProgress(m); return mp.total === 0 ? '할일 없음' : `${mp.pct}%`; })()}</div>
            </div>
            <span>→</span>
          </div>
        `).join('')}
        ${agendaTasks.map(t => `
          <div class="mob-cal-agenda-item" data-agenda-task="${esc(t.task_id)}" role="button" tabindex="0">
            <div style="min-width:0;flex:1">
              <div style="display:flex;align-items:center;gap:6px">${statusBadge(t.status)}<b style="overflow:hidden;text-overflow:ellipsis;white-space:nowrap">${esc(t.title)}</b></div>
              <div class="mono muted" style="font-size:11px">${(() => { const oi = fmtWbsTaskOwner(t); return oi.isHuman ? `사람 ${esc(oi.label)}` : esc(oi.label); })()}</div>
            </div>
            <div style="display:flex;gap:4px;flex-shrink:0">
              <button type="button" class="btn xs" data-shift-task="${esc(t.task_id)}" data-delta="-1" aria-label="하루 앞당기기">◀</button>
              <button type="button" class="btn xs" data-shift-task="${esc(t.task_id)}" data-delta="1" aria-label="하루 미루기">▶</button>
            </div>
          </div>
        `).join('')}
        ${(agendaMs.length === 0 && agendaTasks.length === 0) ? `<div class="muted" style="font-size:12px;padding:6px 2px">선택한 날짜에 예정된 일정이 없습니다.</div>` : ''}
      </section>
    `;

    el.querySelectorAll('[data-wbs-cal-clear-all]').forEach(b => b.addEventListener('click', () => {
      wbsClearSearchInputUi();
      state.milestoneId = '';
      if (typeof syncUrlHashState === 'function') syncUrlHashState({ mode: 'replace' });
      renderWbsCalendarView(el);
    }));
    el.querySelectorAll('#mobWbsSegSwitch button').forEach(b => b.addEventListener('click', () => {
      const seg = b.dataset.mobWbsSeg;
      if (seg === 'calendar') return;
      state.wbsViewMode = 'gantt';
      state.mobWbsPane = seg;
      if (seg === 'timeline' && state.wbsZoom === 'all') state.wbsZoom = 'week';
      renderWbsView(el);
      el.scrollTop = 0;
    }));
    el.querySelector('#btnMobCalAgendaAdd')?.addEventListener('click', () => {
      openCalQuickAddPopover(selIso, window.innerWidth / 2, window.innerHeight / 2);
    });
    el.querySelectorAll('[data-agenda-ms]').forEach(row => row.addEventListener('click', e => {
      const mid = row.dataset.agendaMs;
      if (mid) { e.preventDefault(); openRef({ kind: 'milestone', id: mid }); }
    }));
    el.querySelectorAll('[data-agenda-task]').forEach(row => row.addEventListener('click', e => {
      if (e.target.closest('button')) return;
      const tid = row.dataset.agendaTask;
      if (tid) { e.preventDefault(); openRef({ kind: 'task', id: tid }); }
    }));
    el.querySelectorAll('#wbsModeSwitch button[data-wbsmode]').forEach(b => b.addEventListener('click', () => {
      state.wbsViewMode = b.dataset.wbsmode;
      state.mobWbsPane = b.dataset.wbsmode === 'calendar' ? 'calendar' : 'tree';
      renderWbsView(el);
    }));
    el.querySelectorAll('#calModeSwitch button').forEach(b => b.addEventListener('click', () => {
      state.calMode = b.dataset.calmode;
      renderWbsCalendarView(el);
    }));
    el.querySelector('#btnCalPrev').addEventListener('click', () => {
      const d = new Date(state.calCursorMs || Date.now());
      if (state.calMode === 'week') d.setDate(d.getDate() - 7);
      else d.setMonth(d.getMonth() - 1);
      state.calCursorMs = d.getTime();
      renderWbsCalendarView(el);
    });
    el.querySelector('#btnCalNext').addEventListener('click', () => {
      const d = new Date(state.calCursorMs || Date.now());
      if (state.calMode === 'week') d.setDate(d.getDate() + 7);
      else d.setMonth(d.getMonth() + 1);
      state.calCursorMs = d.getTime();
      renderWbsCalendarView(el);
    });
    el.querySelector('#btnCalToday').addEventListener('click', () => {
      state.calCursorMs = Date.now();
      state.mobCalSelectedDate = fmtIsoInput(Date.now());
      renderWbsCalendarView(el);
    });

    // ±1일 퀵 이동
    el.querySelectorAll('[data-shift-task]').forEach(btn => btn.addEventListener('click', async e => {
      e.stopPropagation();
      const tid = btn.dataset.shiftTask;
      const delta = Number(btn.dataset.delta || 0) * DAY;
      const t = findWbsTask(tid);
      if (!t) return;
      const ns = Number(t.start_at || Date.now()) + delta;
      const nd = Number(t.due_at || ns + DAY) + delta;
      try {
        const r = await api(`/api/tasks/${encodeURIComponent(tid)}`, { method: 'PATCH', body: JSON.stringify({ start_at: ns, due_at: nd }) });
        toast(`"${t.title || '할일'}" 일정이 ${delta > 0 ? '+1일' : '-1일'} 옮겨졌어요.`, 'ok', undoToastAction(r?._undoEntryId));
        await refreshAll();
      } catch (err) { toast(err.message, 'err'); }
    }));

    // 마일스톤 / 과제 클릭 → 인스펙터
    el.querySelectorAll('[data-cal-ms]').forEach(flag => {
      flag.addEventListener('click', e => {
        e.preventDefault();
        e.stopPropagation();
        const mid = flag.dataset.calMs;
        if (mid) openRef({ kind: 'milestone', id: mid });
      });
      flag.addEventListener('dragstart', e => {
        e.dataTransfer.setData('text/plain', JSON.stringify({ kind: 'ms', id: flag.dataset.calMs }));
      });
    });
    el.querySelectorAll('[data-cal-task]').forEach(bar => {
      bar.addEventListener('click', e => {
        e.preventDefault();
        e.stopPropagation();
        const tid = bar.dataset.calTask;
        if (tid) openRef({ kind: 'task', id: tid });
      });
      bar.addEventListener('dragstart', e => {
        e.dataTransfer.setData('text/plain', JSON.stringify({ kind: 'task', id: bar.dataset.calTask }));
      });
    });

    // 날짜 셀 드롭 & 빈 셀 클릭 빠른 추가 팝오버
    el.querySelectorAll('.cal-cell').forEach(cell => {
      cell.addEventListener('dragover', e => { e.preventDefault(); cell.classList.add('drag-over'); });
      cell.addEventListener('dragleave', () => cell.classList.remove('drag-over'));
      cell.addEventListener('drop', async e => {
        e.preventDefault();
        cell.classList.remove('drag-over');
        try {
          const payload = JSON.parse(e.dataTransfer.getData('text/plain') || '{}');
          const targetIso = cell.dataset.calDate;
          if (!payload.id || !targetIso) return;
          let r = null;
          if (payload.kind === 'ms') {
            const m = msList.find(x => x.milestone_id === payload.id);
            const newDue = parseIsoDateMs(targetIso, true);
            const dur = m && m.start_at && m.due_at ? (Number(m.due_at) - Number(m.start_at)) : DAY * 5;
            r = await api(`/api/milestones/${encodeURIComponent(payload.id)}`, {
              method: 'PATCH', body: JSON.stringify({ start_at: newDue - dur, due_at: newDue })
            });
          } else {
            const t = findWbsTask(payload.id);
            const newStart = parseIsoDateMs(targetIso, false);
            const dur = t && t.start_at && t.due_at ? Math.max(DAY, Number(t.due_at) - Number(t.start_at)) : DAY * 2;
            r = await api(`/api/tasks/${encodeURIComponent(payload.id)}`, {
              method: 'PATCH', body: JSON.stringify({ start_at: newStart, due_at: newStart + dur })
            });
          }
          toast('일정이 이동되었습니다.', 'ok', undoToastAction(r?._undoEntryId));
          await refreshAll();
        } catch (err) { toast(err.message, 'err'); }
      });

      cell.addEventListener('click', e => {
        if (e.target.closest('.cal-bar, .cal-ms-flag, .cal-more-btn')) return;
        if (isMobileViewport()) {
          state.mobCalSelectedDate = cell.dataset.calDate;
          renderWbsCalendarView(el);
          return;
        }
        openCalQuickAddPopover(cell.dataset.calDate, e.clientX, e.clientY);
      });
    });

    // R04-08/R04-09: +N 더보기 날짜 팝오버 (모바일 바텀 시트 & MobLayerStack 연동)
    el.querySelectorAll('[data-cal-more]').forEach(btn => btn.addEventListener('click', e => {
      e.stopPropagation();
      closeCalMorePopover();
      const iso = btn.dataset.calMore;
      const dStart = parseIsoDateMs(iso, false);
      const dEnd = parseIsoDateMs(iso, true);
      const dayItems = filteredTasks.filter(t => {
        const s = Number(t.start_at || t.created_at || 0);
        const en = Number(t.due_at || s);
        return s && dStart <= en && dEnd >= s;
      });
      const pop = document.createElement('div');
      pop.id = 'calMorePopover';
      pop.className = 'cal-more-pop';
      pop.style.left = `${Math.min(window.innerWidth - 285, Math.max(12, e.clientX - 40))}px`;
      pop.style.top = `${Math.min(window.innerHeight - 290, Math.max(54, e.clientY + 8))}px`;
      pop.innerHTML = `
        <div class="mob-sheet-grabber" aria-hidden="true"></div>
        <div style="display:flex;justify-content:space-between;align-items:center"><b class="mono">${esc(iso)} (${dayItems.length}건)</b><button type="button" class="btn xs ghost" id="btnCloseCalMore" aria-label="닫기">✕</button></div>
        ${dayItems.map(t => `<button type="button" class="tree-item" data-pop-task="${esc(t.task_id)}"><span class="t-left">${statusBadge(t.status)}<span class="t-txt">${esc(t.title)}</span></span></button>`).join('')}
      `;
      document.body.appendChild(pop);
      let closed = false;
      const onDocClick = ev => { if (!pop.contains(ev.target)) closeMore(); };
      const closeMore = () => {
        if (closed) return;
        closed = true;
        if (state._closeCalMore === closeMore) state._closeCalMore = null;
        pop.remove();
        document.removeEventListener('click', onDocClick);
        MobLayerStack.popLayer('calpop');
      };
      state._closeCalMore = closeMore;
      MobLayerStack.pushLayer('calpop', closeMore);
      setTimeout(() => { if (!closed) document.addEventListener('click', onDocClick); }, 0);
      pop.querySelector('#btnCloseCalMore')?.addEventListener('click', closeMore);
      pop.querySelectorAll('[data-pop-task]').forEach(b => b.addEventListener('click', () => {
        const tid = b.dataset.popTask;
        closeMore();
        if (tid) openRef({ kind: 'task', id: tid });
      }));
    }));
    });
  }

  function openCalQuickAddPopover(isoDate, clientX, clientY) {
    document.getElementById('calQuickPopover')?.remove();
    const pop = document.createElement('div');
    pop.id = 'calQuickPopover';
    pop.className = 'cal-popover';
    const left = Math.min(window.innerWidth - 320, Math.max(12, clientX - 100));
    const top = Math.min(window.innerHeight - 250, Math.max(54, clientY + 8));
    pop.style.left = `${left}px`;
    pop.style.top = `${top}px`;
    const arList = state.areas || [];
    const msList = state.overview?.milestones || [];
    pop.innerHTML = `
      <div class="mob-sheet-grabber" aria-hidden="true"></div>
      <div style="display:flex;justify-content:space-between;align-items:center">
        <b style="font-size:12px">${icoSvg('calendar', 12)} ${esc(isoDate)} 빠른 추가</b>
        <button type="button" class="btn xs ghost" id="btnCloseCalPop" aria-label="닫기">✕</button>
      </div>
      <div class="seg-pill" id="calPopKind" style="align-self:flex-start">
        <button type="button" data-ck="task" class="active">할일</button>
        <button type="button" data-ck="ms">목표</button>
      </div>
      <div class="f-group"><label>제목</label><input id="calPopTitle" placeholder="제목 입력..." autofocus></div>
      <div class="f-group" id="calPopAreaWrap"><label>영역</label>
        <select id="calPopArea">${arList.map(a => `<option value="${esc(a.area_id)}">${esc(a.name)}</option>`).join('')}</select>
      </div>
      <div style="display:flex;gap:6px;justify-content:flex-end">
        <button type="button" class="btn sm primary" id="btnSaveCalPop">추가</button>
      </div>
    `;
    document.body.appendChild(pop);
    const closeQuickPop = () => { pop.remove(); MobLayerStack.popLayer('calpop'); };
    MobLayerStack.pushLayer('calpop', closeQuickPop);
    let kind = 'task';
    pop.querySelector('#btnCloseCalPop').addEventListener('click', closeQuickPop);
    pop.querySelectorAll('#calPopKind button').forEach(b => b.addEventListener('click', () => {
      kind = b.dataset.ck;
      pop.querySelectorAll('#calPopKind button').forEach(x => x.classList.toggle('active', x === b));
      pop.querySelector('#calPopAreaWrap').style.display = kind === 'task' ? 'flex' : 'none';
    }));
    pop.querySelector('#calPopTitle')?.addEventListener('keydown', e => {
      const ime = (typeof isImeComposing === "function") ? isImeComposing(e) : Boolean(e && (e.isComposing || e.keyCode === 229 || e.which === 229));
      if (ime) return;
      if (e.key === 'Enter') { e.preventDefault(); pop.querySelector('#btnSaveCalPop')?.click(); }
      else if (e.key === 'Escape') { e.preventDefault(); closeQuickPop(); }
    });
    pop.querySelector('#btnSaveCalPop').addEventListener('click', async () => {
      const title = pop.querySelector('#calPopTitle').value.trim();
      if (!title) return toast('제목을 입력하세요.', 'err');
      const pid = activeProjectIdFallback();
      const activeMsId = state.milestoneId ? String(state.milestoneId).trim() : null;
      try {
        if (kind === 'ms') {
          await api('/api/milestones', {
            method: 'POST',
            body: JSON.stringify({ project_id: pid, title, start_at: parseIsoDateMs(isoDate, false), due_at: parseIsoDateMs(isoDate, true) })
          });
          closeQuickPop();
          toast('목표가 추가되었습니다.', 'ok');
        } else {
          const created = await api('/api/tasks', {
            method: 'POST',
            body: JSON.stringify({
              project_id: pid,
              area_id: pop.querySelector('#calPopArea').value || (arList[0]?.area_id || 'shared'),
              milestone_id: activeMsId,
              title,
              start_at: parseIsoDateMs(isoDate, false),
              due_at: parseIsoDateMs(isoDate, true)
            })
          });
          closeQuickPop();
          wbsShowQuickAddToast(created, title, activeMsId);
        }
        await refreshAll();
      } catch (err) { toast(err.message, 'err'); }
    });
  }
