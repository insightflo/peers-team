  // =========================================================
  // V024-HOME-STATUS: 순수 홈 모델 계산기 (DOM·state 비의존)
  // buildHomeModel({ tasks, milestones, devices, inbox, flow, projects, projectId, now })
  // =========================================================
  const HOME_DAY_MS = 86400000;
  const HOME_ONLINE_MS = 2 * 60 * 1000;
  const HOME_SLOW_MS = 10 * 60 * 1000;
  const HOME_ACTIVE_TASK_STATUSES = new Set(['dispatched', 'accepted', 'running', 'verifying']);
  const HOME_VALID_HEALTHS = new Set(['done', 'cancelled', 'no_date', 'late', 'at_risk', 'on_track']);
  const HOME_VALID_PRESENCES = new Set(['online', 'slow', 'silent', 'never', 'revoked']);

  function hmFiniteNonNeg(v) {
    if (v === null || v === undefined || v === '' || typeof v === 'boolean') return null;
    const n = Number(v);
    if (!Number.isFinite(n)) return null;
    return Math.max(0, n);
  }

  function hmFiniteInt(v) {
    if (v === null || v === undefined || v === '' || typeof v === 'boolean') return null;
    const n = Number(v);
    if (!Number.isFinite(n)) return null;
    return Math.trunc(n);
  }

  function hmTaskDone(st) {
    const s = String(st || '').trim().toLowerCase();
    return s === 'done' || s === 'human_closed';
  }

  function hmTaskCancelled(st) {
    return String(st || '').trim().toLowerCase() === 'cancelled';
  }

  function hmTaskMaybeStuck(t) {
    if (!t || typeof t !== 'object') return false;
    const st = String(t.status || '').trim().toLowerCase();
    if (st === 'blocked' || st === 'done' || st === 'human_closed' || st === 'cancelled' || st === 'verified') return false;
    if (typeof t.maybe_stuck === 'boolean') return t.maybe_stuck;
    if (t.device_silent === true) return true;
    if (!HOME_ACTIVE_TASK_STATUSES.has(st)) return false;
    const dp = String(t.device_presence || '').trim().toLowerCase();
    return dp === 'silent' || dp === 'never';
  }

  function hmTaskLiveWorking(t, nowMs) {
    if (!t || typeof t !== 'object') return false;
    const st = String(t.status || '').trim().toLowerCase();
    if (st !== 'running' && st !== 'verifying') return false;
    if (hmTaskMaybeStuck(t)) return false;
    if (t.device_silent === true) return false;
    const dp = String(t.device_presence || '').trim().toLowerCase();
    if (dp === 'silent' || dp === 'never' || dp === 'revoked') return false;
    const hasLivenessField = (t.lease_until !== undefined && t.lease_until !== null)
      || (t.last_heartbeat !== undefined && t.last_heartbeat !== null)
      || (t.updated_at !== undefined && t.updated_at !== null);
    if (!hasLivenessField) return true;
    const lease = Number(t.lease_until || 0);
    if (Number.isFinite(lease) && lease > nowMs) return true;
    const hb = Number(t.last_heartbeat || 0);
    if (Number.isFinite(hb) && hb > 0 && (nowMs - hb) <= HOME_SLOW_MS) return true;
    const upd = Number(t.updated_at || 0);
    if (Number.isFinite(upd) && upd > 0 && (nowMs - upd) <= HOME_SLOW_MS) return true;
    return false;
  }

  function hmDevicePresence(d, nowMs) {
    if (!d || typeof d !== 'object') return 'never';
    const rawStatus = String(d.status || '').trim().toLowerCase();
    const rawPres = String(d.presence || '').trim().toLowerCase();
    if (rawStatus === 'revoked' || rawPres === 'revoked') return 'revoked';
    if (HOME_VALID_PRESENCES.has(rawPres)) return rawPres;
    const ts = Number(d.last_seen_at || 0);
    if (!Number.isFinite(ts) || ts <= 0) return 'never';
    const age = Math.max(0, nowMs - ts);
    if (age <= HOME_ONLINE_MS) return 'online';
    if (age <= HOME_SLOW_MS) return 'slow';
    return 'silent';
  }

  function hmMilestoneHealth(m, msTasks, nowMs) {
    const src = m && typeof m === 'object' ? m : {};
    const st = String(src.status || '').trim().toLowerCase();
    const rawHealth = String(src.health || '').trim().toLowerCase();
    const dueMs = hmFiniteNonNeg(src.due_at);
    const hasDue = dueMs !== null && dueMs > 0;
    const total = hmFiniteNonNeg(src.total_count) ?? (msTasks ? msTasks.length : null);
    const done = hmFiniteNonNeg(src.done_count) ?? (msTasks ? msTasks.filter(t => hmTaskDone(t.status)).length : null);
    const remaining = (total !== null && done !== null) ? Math.max(0, total - done) : null;

    let health = HOME_VALID_HEALTHS.has(rawHealth) ? rawHealth : null;
    if (!health) {
      if (st === 'cancelled') health = 'cancelled';
      else if (st === 'done' || (total !== null && total > 0 && done === total)) health = 'done';
      else if (st === 'at_risk') health = 'at_risk';
      else if (!hasDue) health = 'no_date';
      else if (dueMs < nowMs && (remaining === null || remaining > 0 || total === 0)) health = 'late';
      else health = 'on_track';
    } else if (health === 'late' && total !== null && total > 0 && done === total) {
      // Tasks are all completed in the provided task slice
      health = 'done';
    }

    let daysLeft = hmFiniteInt(src.days_left);
    let daysOverdue = hmFiniteNonNeg(src.days_overdue);
    if (hasDue) {
      if (dueMs < nowMs) {
        if (daysOverdue === null) daysOverdue = Math.floor((nowMs - dueMs) / HOME_DAY_MS);
        if (daysLeft === null) daysLeft = -Math.floor((nowMs - dueMs) / HOME_DAY_MS);
      } else {
        if (daysLeft === null) daysLeft = Math.ceil((dueMs - nowMs) / HOME_DAY_MS);
        if (daysOverdue === null) daysOverdue = 0;
      }
    }
    return { health, daysLeft, daysOverdue, hasDue, dueMs: hasDue ? dueMs : null, total, done, remaining };
  }

  function hmFormatDueDate(dueMs, nowMs) {
    if (dueMs === null || !Number.isFinite(dueMs) || dueMs <= 0) return '';
    const d = new Date(dueMs);
    if (Number.isNaN(d.getTime())) return '';
    const cur = new Date(nowMs);
    const mm = d.getMonth() + 1;
    const dd = d.getDate();
    if (d.getFullYear() !== cur.getFullYear()) return `${d.getFullYear()}.${mm}.${dd}`;
    return `${mm}월 ${dd}일`;
  }

  function hmWaitingIds(b) {
    if (!b || typeof b !== 'object') return [];
    const arr = Array.isArray(b.waiting_task_ids)
      ? b.waiting_task_ids
      : (Array.isArray(b.waiting_tasks) ? b.waiting_tasks : []);
    return arr.map(v => String(v || '').trim()).filter(Boolean);
  }

  function hmPickBlockedBottleneck(m) {
    const list = Array.isArray(m && m.bottlenecks) ? m.bottlenecks : [];
    const blockedOnly = list.filter(b => b && String(b.status || '').trim().toLowerCase() === 'blocked');
    if (!blockedOnly.length) return null;
    blockedOnly.sort((a, b) => {
      const wa = hmWaitingIds(a).length;
      const wb = hmWaitingIds(b).length;
      if (wb !== wa) return wb - wa;
      return String(a.task_id || a.title || '').localeCompare(String(b.task_id || b.title || ''));
    });
    const top = blockedOnly[0];
    return {
      taskId: String(top.task_id || '').trim() || null,
      title: String(top.title || top.task_id || '').trim(),
      waitingCount: hmWaitingIds(top).length,
    };
  }

  function hmMilestoneWaitingCount(m, msTasks) {
    const explicit = hmFiniteNonNeg(m && (m.waiting_count ?? m.waiting_task_count));
    if (explicit !== null) return Math.floor(explicit);
    const ids = new Set();
    if (Array.isArray(msTasks)) {
      msTasks.forEach(t => {
        if (t && !hmTaskDone(t.status) && !hmTaskCancelled(t.status)) {
          ids.add(String(t.task_id || `${ids.size}`));
        }
      });
    }
    const bottlenecks = Array.isArray(m && m.bottlenecks) ? m.bottlenecks : [];
    bottlenecks.forEach(b => {
      hmWaitingIds(b).forEach(id => ids.add(id));
    });
    if (ids.size > 0) return ids.size;
    const total = hmFiniteNonNeg(m && m.total_count);
    const done = hmFiniteNonNeg(m && m.done_count);
    if (total !== null && done !== null) return Math.max(0, Math.floor(total - done));
    return 0;
  }

  function hmSortMilestones(entries) {
    return entries.slice().sort((a, b) => {
      if (b.waiting !== a.waiting) return b.waiting - a.waiting;
      const aHas = a.meta.hasDue;
      const bHas = b.meta.hasDue;
      if (aHas !== bHas) return aHas ? -1 : 1;
      if (aHas && bHas && a.meta.dueMs !== b.meta.dueMs) return a.meta.dueMs - b.meta.dueMs;
      return String(a.m.milestone_id || '').localeCompare(String(b.m.milestone_id || ''));
    });
  }

  function hmMilestoneLabel(m, scopePid, projectMap) {
    const title = String((m && (m.title || m.name || m.milestone_id)) || '').trim() || '목표';
    if (scopePid) return title;
    const pid = String((m && m.project_id) || '').trim();
    const projName = String((m && m.project_name) || (pid && projectMap.get(pid)) || '').trim();
    return projName ? `${projName}: ${title}` : title;
  }

  function hmStuckReason(t) {
    const explicit = String((t && t.stuck_reason) || '').trim();
    if (explicit) return explicit;
    const mins = hmFiniteNonNeg(t && t.device_silent_minutes);
    const dp = String((t && t.device_presence) || '').trim().toLowerCase();
    if (dp === 'never') return '연결된 장치에서 아직 신호가 없어요.';
    if (mins !== null) return `${Math.floor(mins)}분째 신호가 없어요.`;
    return '진행 신호가 끊겼어요.';
  }

  function hmCleanTitle(raw, fallback) {
    const s = String(raw || '')
      .replace(/^\[(?:P\d+|area-violation|one-way|two-way|blocker|risk|decision|need[-_ ]?human)\]\s*/i, '')
      .replace(/^(?:막힘|검증 기다림|영역 승인 대기|작업 제안 승인 대기)\s*:\s*/i, '')
      .trim();
    return s || String(fallback || '확인 필요');
  }

  function hmReasonSentence(raw, fallback) {
    const s = String(raw || '').replace(/\s+/g, ' ').trim();
    if (!s) return fallback;
    return /[.!?요다]$/.test(s) ? s : `${s}.`;
  }

  function buildHomeModel(input) {
    const opts = input && typeof input === 'object' ? input : {};
    const rawTasks = Array.isArray(opts.tasks) ? opts.tasks : null;
    const rawMilestones = Array.isArray(opts.milestones) ? opts.milestones : null;
    const rawDevices = Array.isArray(opts.devices) ? opts.devices : null;
    const rawInbox = Array.isArray(opts.inbox) ? opts.inbox : null;
    const rawFlow = (opts.flow && typeof opts.flow === 'object') ? opts.flow : null;
    const rawProjects = Array.isArray(opts.projects) ? opts.projects : [];
    const scopePid = String(opts.projectId || '').trim();
    const nowMs = (opts.now !== undefined && opts.now !== null && Number.isFinite(Number(opts.now)))
      ? Number(opts.now)
      : Date.now();
    const hubKpi = (opts.kpi && typeof opts.kpi === 'object')
      ? opts.kpi
      : ((opts.overview && opts.overview.kpi && typeof opts.overview.kpi === 'object') ? opts.overview.kpi : null);

    const projectMap = new Map();
    rawProjects.forEach(p => {
      if (p && p.project_id) projectMap.set(String(p.project_id), String(p.name || p.project_id));
    });

    const scopedTasks = rawTasks
      ? rawTasks.filter(t => t && (!scopePid || !t.project_id || String(t.project_id) === scopePid))
      : null;
    const scopedMilestones = rawMilestones
      ? rawMilestones.filter(m => m && (!scopePid || !m.project_id || String(m.project_id) === scopePid))
      : null;
    const scopedInbox = rawInbox
      ? rawInbox.filter(it => it && (!scopePid || !it.project_id || String(it.project_id) === scopePid))
      : null;

    const countableTasks = scopedTasks ? scopedTasks.filter(t => !hmTaskCancelled(t.status)) : null;
    const remainingTasks = countableTasks ? countableTasks.filter(t => !hmTaskDone(t.status)) : null;
    const doneTasksFromList = countableTasks ? countableTasks.filter(t => hmTaskDone(t.status)) : null;

    // ---------------------------------------------------------
    // 1. Live working & participant reason summary (null-safe)
    // ---------------------------------------------------------
    const liveDevices = rawDevices
      ? rawDevices.filter(d => d && hmDevicePresence(d, nowMs) !== 'revoked')
      : null;

    const devicePresenceByHost = new Map();
    if (liveDevices) {
      liveDevices.forEach(d => {
        const pres = hmDevicePresence(d, nowMs);
        if (d.host_id) devicePresenceByHost.set(String(d.host_id), pres);
        if (d.display_name) devicePresenceByHost.set(String(d.display_name), pres);
      });
    }

    // Map each task to its effective presence
    const effectiveTaskStuck = t => {
      if (!t || typeof t !== 'object') return false;
      const st = String(t.status || '').trim().toLowerCase();
      if (st === 'blocked' || st === 'done' || st === 'human_closed' || st === 'cancelled' || st === 'verified') return false;
      if (hmTaskMaybeStuck(t)) return true;
      if (!HOME_ACTIVE_TASK_STATUSES.has(st)) return false;
      const host = String(t.assignee_host || t.host_id || t.assignee_id || '').trim();
      const pres = host ? devicePresenceByHost.get(host) : null;
      return pres === 'silent' || pres === 'never';
    };

    let liveWorking = hmFiniteNonNeg(hubKpi && hubKpi.live_working_tasks);
    if (liveWorking !== null) liveWorking = Math.floor(liveWorking);
    else if (countableTasks) liveWorking = countableTasks.filter(t => !effectiveTaskStuck(t) && hmTaskLiveWorking(t, nowMs)).length;

    let workingActive = null;
    let workingTotal = null;
    let workingSub = '집계 없음';

    // Collect member roster from devices (or assignee fallback)
    const roster = [];
    const seenPeers = new Set();
    let rosterHasActiveField = false;
    if (liveDevices) {
      liveDevices.forEach(d => {
        const pres = hmDevicePresence(d, nowMs);
        const members = Array.isArray(d.members) ? d.members : [];
        members.forEach(m => {
          if (!m) return;
          const pid = String(m.peer_id || m.id || m.name || '').trim();
          if (!pid || seenPeers.has(pid)) return;
          seenPeers.add(pid);
          if (m.active_tasks !== undefined && m.active_tasks !== null && Number.isFinite(Number(m.active_tasks))) {
            rosterHasActiveField = true;
          }
          roster.push({
            id: pid,
            hostId: String(d.host_id || ''),
            presence: pres,
            activeTasks: hmFiniteNonNeg(m.active_tasks),
            quietTasks: hmFiniteNonNeg(m.quiet_tasks),
          });
        });
      });
    }

    if (roster.length > 0 && (countableTasks || rosterHasActiveField)) {
      let activeCnt = 0;
      let verifyingWaitCnt = 0;
      let blockedCnt = 0;
      let silentCnt = 0;
      let slowCnt = 0;
      let idleCnt = 0;

      roster.forEach(p => {
        const pTasks = countableTasks
          ? countableTasks.filter(t => {
            const aid = String(t.assignee_id || '').trim();
            const hid = String(t.assignee_host || '').trim();
            return aid === p.id || (hid && hid === p.id);
          })
          : [];
        const hasLiveRun = pTasks.some(t => String(t.status || '').trim().toLowerCase() === 'running' && !effectiveTaskStuck(t));
        const hasVerifying = pTasks.some(t => String(t.status || '').trim().toLowerCase() === 'verifying' && !effectiveTaskStuck(t));
        const hasBlocked = pTasks.some(t => String(t.status || '').trim().toLowerCase() === 'blocked');
        const hasStuck = pTasks.some(t => effectiveTaskStuck(t));

        if (p.presence === 'silent' || p.presence === 'never' || hasStuck) {
          silentCnt += 1;
        } else if (hasLiveRun) {
          activeCnt += 1;
        } else if (hasVerifying) {
          verifyingWaitCnt += 1;
        } else if (hasBlocked) {
          blockedCnt += 1;
        } else if (pTasks.length === 0 && p.activeTasks !== null) {
          const quiet = p.quietTasks !== null ? Math.floor(p.quietTasks) : 0;
          if (Math.max(0, Math.floor(p.activeTasks) - quiet) > 0) activeCnt += 1;
          else if (p.presence === 'slow') slowCnt += 1;
          else idleCnt += 1;
        } else if (p.presence === 'slow') {
          slowCnt += 1;
        } else {
          idleCnt += 1;
        }
      });

      workingActive = activeCnt;
      workingTotal = roster.length;
      if (liveWorking === null) liveWorking = activeCnt;

      const restParts = [];
      if (verifyingWaitCnt > 0) restParts.push(`검증 기다림 ${verifyingWaitCnt}`);
      if (blockedCnt > 0) restParts.push(`막힘 ${blockedCnt}`);
      if (silentCnt > 0) restParts.push(`신호 없음 ${silentCnt}`);
      if (slowCnt > 0) restParts.push(`응답 느림 ${slowCnt}`);
      if (idleCnt > 0) restParts.push(`대기 ${idleCnt}`);
      workingSub = (workingTotal - workingActive === 0) ? '모두 일하는 중' : (restParts.join(' · ') || `대기 ${workingTotal - workingActive}`);
    } else if (liveDevices && liveDevices.length === 0) {
      workingActive = 0;
      workingTotal = 0;
      workingSub = '연결된 장치 없음';
    } else if (liveDevices && roster.length === 0) {
      // Devices exist without member rosters — classify by device/tasks honestly
      if (countableTasks) {
        let activeCnt = 0;
        let verifyingWaitCnt = 0;
        let blockedCnt = 0;
        let silentCnt = 0;
        let slowCnt = 0;
        liveDevices.forEach(d => {
          const pres = hmDevicePresence(d, nowMs);
          const dHost = String(d.host_id || '').trim();
          const dName = String(d.display_name || '').trim();
          const dTasks = countableTasks.filter(t => {
            const aid = String(t.assignee_id || '').trim();
            const hid = String(t.assignee_host || '').trim();
            return (dHost && (aid === dHost || hid === dHost)) || (dName && (aid === dName || hid === dName));
          });
          const hasLiveRun = dTasks.some(t => String(t.status || '').trim().toLowerCase() === 'running' && !effectiveTaskStuck(t));
          const hasVerifying = dTasks.some(t => String(t.status || '').trim().toLowerCase() === 'verifying' && !effectiveTaskStuck(t));
          const hasBlocked = dTasks.some(t => String(t.status || '').trim().toLowerCase() === 'blocked');
          const hasStuck = dTasks.some(t => effectiveTaskStuck(t));
          if (pres === 'silent' || pres === 'never' || hasStuck) silentCnt += 1;
          else if (hasLiveRun) activeCnt += 1;
          else if (hasVerifying) verifyingWaitCnt += 1;
          else if (hasBlocked) blockedCnt += 1;
          else if (pres === 'slow') slowCnt += 1;
        });
        workingActive = activeCnt;
        workingTotal = liveDevices.length;
        const idleCnt = Math.max(0, workingTotal - activeCnt - verifyingWaitCnt - blockedCnt - silentCnt - slowCnt);
        const restParts = [];
        if (verifyingWaitCnt > 0) restParts.push(`검증 기다림 ${verifyingWaitCnt}`);
        if (blockedCnt > 0) restParts.push(`막힘 ${blockedCnt}`);
        if (silentCnt > 0) restParts.push(`신호 없음 ${silentCnt}`);
        if (slowCnt > 0) restParts.push(`응답 느림 ${slowCnt}`);
        if (idleCnt > 0) restParts.push(`대기 ${idleCnt}`);
        workingSub = (workingTotal - workingActive === 0) ? '모두 일하는 중' : (restParts.join(' · ') || `대기 ${workingTotal - workingActive}`);
      } else {
        const onlineDevs = liveDevices.filter(d => hmDevicePresence(d, nowMs) === 'online').length;
        const dSlow = liveDevices.filter(d => hmDevicePresence(d, nowMs) === 'slow').length;
        const dSilent = liveDevices.filter(d => hmDevicePresence(d, nowMs) === 'silent').length;
        const dNever = liveDevices.filter(d => hmDevicePresence(d, nowMs) === 'never').length;
        workingActive = onlineDevs;
        workingTotal = liveDevices.length;
        const parts = [];
        if (dSlow > 0) parts.push(`응답 느림 ${dSlow}`);
        if (dSilent + dNever > 0) parts.push(`신호 없음 ${dSilent + dNever}`);
        workingSub = (workingTotal - workingActive === 0) ? '모두 정상 연결' : (parts.join(' · ') || `대기 ${workingTotal - workingActive}`);
      }
    } else if (countableTasks) {
      const activeTasks = countableTasks.filter(t => HOME_ACTIVE_TASK_STATUSES.has(String(t.status || '').trim().toLowerCase()));
      const stuckCnt = activeTasks.filter(t => effectiveTaskStuck(t)).length;
      workingActive = liveWorking;
      workingTotal = activeTasks.length;
      if (workingTotal === 0) {
        workingSub = '진행 중 할일 없음';
      } else {
        const rest = Math.max(0, workingTotal - (workingActive || 0));
        if (rest === 0) workingSub = '모두 일하는 중';
        else {
          const parts = [];
          if (stuckCnt > 0) parts.push(`신호 없음 ${stuckCnt}`);
          const waitCnt = Math.max(0, rest - stuckCnt);
          if (waitCnt > 0) parts.push(`검증 기다림 ${waitCnt}`);
          workingSub = parts.join(' · ');
        }
      }
    }

    // ---------------------------------------------------------
    // 2. Analyze milestones (for status sentence & late KPI)
    // ---------------------------------------------------------
    const msEntries = scopedMilestones
      ? scopedMilestones
        .map(m => {
          const mid = String(m.milestone_id || '').trim();
          const msTasks = countableTasks
            ? countableTasks.filter(t => mid && String(t.milestone_id || '') === mid)
            : null;
          const msRemaining = msTasks ? msTasks.filter(t => !hmTaskDone(t.status)) : null;
          const meta = hmMilestoneHealth(m, msTasks, nowMs);
          const waiting = hmMilestoneWaitingCount(m, msTasks);
          return { m, msTasks, msRemaining, meta, waiting };
        })
        .filter(e => e.meta.health !== 'cancelled')
      : null;

    const lateEntries = msEntries ? msEntries.filter(e => e.meta.health === 'late') : null;
    const atRiskEntries = msEntries ? msEntries.filter(e => e.meta.health === 'at_risk') : null;

    // ---------------------------------------------------------
    // 3. Status sentence (top-to-bottom first matching rule)
    // ---------------------------------------------------------
    let status;
    if (!scopedTasks || !scopedMilestones) {
      status = {
        tone: 'unknown',
        rule: 'unknown',
        headline: '상태 집계 없음',
        subtext: '할일 또는 목표 정보를 아직 불러오지 못했어요.',
        milestoneId: null,
        projectId: scopePid || null,
      };
    } else {
      const hasUnverifiedRemaining = e => {
        if (e.msTasks && e.msTasks.length > 0) {
          return e.msRemaining.some(t => String(t.status || '').trim().toLowerCase() !== 'verified');
        }
        const total = e.meta.total;
        const done = e.meta.done;
        if (total !== null && done !== null) {
          const rem = Math.max(0, total - done);
          if (rem === 0) return false;
          const verified = hmFiniteNonNeg(e.m.verified_count);
          if (verified !== null) return verified < rem;
          return true;
        }
        return false;
      };

      const allRemainingVerified = e => {
        if (e.msTasks && e.msTasks.length > 0) {
          return e.msRemaining.length > 0 && e.msRemaining.every(t => String(t.status || '').trim().toLowerCase() === 'verified');
        }
        const total = e.meta.total;
        const done = e.meta.done;
        const verified = hmFiniteNonNeg(e.m.verified_count);
        if (total !== null && done !== null && verified !== null) {
          const rem = Math.max(0, total - done);
          return rem > 0 && verified >= rem;
        }
        return false;
      };

      const lateUnverified = hmSortMilestones(lateEntries.filter(hasUnverifiedRemaining));
      const atRiskSorted = hmSortMilestones(atRiskEntries);
      const blockedTasks = countableTasks.filter(t => String(t.status || '').trim().toLowerCase() === 'blocked');
      const stuckTasks = countableTasks.filter(t => String(t.status || '').trim().toLowerCase() !== 'blocked' && effectiveTaskStuck(t));
      const stalledCount = blockedTasks.length + stuckTasks.length;
      const lateVerifiedOnly = hmSortMilestones(lateEntries.filter(allRemainingVerified));
      const last7Done = rawFlow && rawFlow.last7 && typeof rawFlow.last7 === 'object'
        ? hmFiniteNonNeg(rawFlow.last7.done)
        : null;

      if (lateUnverified.length > 0) {
        // Rule 1
        const top = lateUnverified[0];
        const label = hmMilestoneLabel(top.m, scopePid, projectMap);
        const days = top.meta.daysOverdue;
        const headline = (days !== null && days > 0)
          ? `${label} 목표가 ${days}일 늦었어요`
          : `${label} 목표가 늦었어요`;
        status = {
          tone: 'danger',
          rule: 1,
          headline,
          subtext: top.meta.remaining !== null && top.meta.remaining > 0
            ? `남은 할일 ${top.meta.remaining}개가 아직 끝나지 않았어요.`
            : '마감일이 지났으니 남은 할일을 확인해 주세요.',
          milestoneId: String(top.m.milestone_id || '') || null,
          projectId: String(top.m.project_id || scopePid || '') || null,
        };
      } else if (atRiskSorted.length > 0) {
        // Rule 2
        const top = atRiskSorted[0];
        const label = hmMilestoneLabel(top.m, scopePid, projectMap);
        const blocker = hmPickBlockedBottleneck(top.m);
        const blockerSentence = blocker
          ? (blocker.waitingCount > 0
            ? ` ${blocker.title} 할일부터 풀면 ${blocker.waitingCount}개가 움직여요.`
            : ` ${blocker.title} 할일부터 풀어 주세요.`)
          : '';
        let subtext = '';
        if (top.meta.daysLeft !== null && top.meta.total !== null && top.meta.done !== null) {
          const dayClause = top.meta.daysLeft >= 0
            ? `${top.meta.daysLeft}일 남았는데`
            : `${Math.abs(top.meta.daysLeft)}일 지났는데`;
          subtext = `${dayClause} 할일 ${top.meta.total}개 중 ${top.meta.done}개만 끝났어요.${blockerSentence}`;
        } else if (top.meta.total !== null && top.meta.done !== null) {
          subtext = `할일 ${top.meta.total}개 중 ${top.meta.done}개만 끝났어요.${blockerSentence}`;
        } else if (blockerSentence) {
          subtext = blockerSentence.trim();
        } else {
          subtext = '진척 속도가 느려 확인이 필요해요.';
        }
        status = {
          tone: 'warn',
          rule: 2,
          headline: `${label} 목표가 늦어질 수 있어요`,
          subtext,
          milestoneId: String(top.m.milestone_id || '') || null,
          projectId: String(top.m.project_id || scopePid || '') || null,
        };
      } else if (stalledCount > 0) {
        // Rule 3 (+ Rule 4 combined detail when late verified-only milestone also exists)
        const parts = [];
        if (blockedTasks.length > 0) parts.push(`막힘 ${blockedTasks.length}개`);
        if (stuckTasks.length > 0) parts.push(`멈춘 것 같음 ${stuckTasks.length}개`);
        if (lateVerifiedOnly.length > 0) {
          const lv = lateVerifiedOnly[0];
          const lvLabel = hmMilestoneLabel(lv.m, scopePid, projectMap);
          status = {
            tone: 'warn',
            rule: 3,
            headline: `멈춘 할일이 ${stalledCount}개 있어요. ${lvLabel} 목표는 확인만 하면 끝나요.`,
            subtext: parts.join(' · '),
            milestoneId: String(lv.m.milestone_id || '') || null,
            projectId: String(lv.m.project_id || scopePid || '') || null,
          };
        } else {
          status = {
            tone: 'warn',
            rule: 3,
            headline: `멈춘 할일이 ${stalledCount}개 있어요`,
            subtext: parts.join(' · '),
            milestoneId: null,
            projectId: scopePid || null,
          };
        }
      } else if (lateVerifiedOnly.length > 0) {
        // Rule 4
        const top = lateVerifiedOnly[0];
        const label = hmMilestoneLabel(top.m, scopePid, projectMap);
        status = {
          tone: 'info',
          rule: 4,
          headline: `${label} 목표는 확인만 하면 끝나요`,
          subtext: '남은 할일이 모두 검증 완료 상태예요.',
          milestoneId: String(top.m.milestone_id || '') || null,
          projectId: String(top.m.project_id || scopePid || '') || null,
        };
      } else if (remainingTasks.length > 0 && last7Done === 0 && liveWorking === 0) {
        // Rule 5 (only when flow.last7.done is explicitly 0 and liveWorking is explicitly 0)
        status = {
          tone: 'muted',
          rule: 5,
          headline: '7일째 움직임이 없어요',
          subtext: `남은 할일 ${remainingTasks.length}개 · 일하는 중 없음`,
          milestoneId: null,
          projectId: scopePid || null,
        };
      } else if (remainingTasks.length === 0 && (countableTasks.length > 0 || scopedMilestones.length > 0)) {
        // Rule 6
        status = {
          tone: 'ok',
          rule: 6,
          headline: '할일을 모두 끝냈어요',
          subtext: countableTasks.length > 0
            ? `완료 ${doneTasksFromList.length}/${countableTasks.length}`
            : '등록된 할일이 없어요.',
          milestoneId: null,
          projectId: scopePid || null,
        };
      } else if (countableTasks.length === 0 && scopedMilestones.length === 0) {
        // Empty workspace — honest neutral state, never claim "정상" or "0"
        status = {
          tone: 'unknown',
          rule: 'empty',
          headline: '아직 등록된 할일과 목표가 없어요',
          subtext: '첫 프로젝트와 목표를 등록하면 상태를 알려드려요.',
          milestoneId: null,
          projectId: scopePid || null,
        };
      } else {
        // Rule 7
        const upcoming = msEntries
          .filter(e => e.meta.health !== 'done' && e.meta.hasDue)
          .sort((a, b) => a.meta.dueMs - b.meta.dueMs);
        const nextMs = upcoming[0] || null;
        let subtext = '';
        if (nextMs) {
          const nextLabel = hmMilestoneLabel(nextMs.m, scopePid, projectMap);
          const dateTxt = hmFormatDueDate(nextMs.meta.dueMs, nowMs);
          const dTag = nextMs.meta.daysLeft !== null && nextMs.meta.daysLeft >= 0 ? ` (D-${nextMs.meta.daysLeft})` : '';
          subtext = `다음 목표: ${nextLabel} · ${dateTxt}${dTag}`;
        }
        status = {
          tone: 'ok',
          rule: 7,
          headline: '순조로워요',
          subtext,
          milestoneId: nextMs ? (String(nextMs.m.milestone_id || '') || null) : null,
          projectId: nextMs ? (String(nextMs.m.project_id || scopePid || '') || null) : (scopePid || null),
        };
      }
    }

    // ---------------------------------------------------------
    // 4. PR 3-ready derived insights (overlaps & unassigned ready)
    // ---------------------------------------------------------
    const possibleOverlaps = [];
    if (countableTasks) {
      const byArea = new Map();
      countableTasks.forEach(t => {
        const st = String(t.status || '').trim().toLowerCase();
        if (st !== 'running' && st !== 'verifying') return;
        const area = String(t.area_id || '').trim();
        const who = String(t.assignee_id || '').trim();
        if (!area || !who) return;
        if (!byArea.has(area)) byArea.set(area, []);
        byArea.get(area).push(t);
      });
      byArea.forEach((list, areaId) => {
        const assignees = Array.from(new Set(list.map(t => String(t.assignee_id || '').trim()).filter(Boolean)));
        if (assignees.length >= 2) {
          possibleOverlaps.push({
            areaId,
            assignees,
            taskIds: list.map(t => String(t.task_id || '')).filter(Boolean),
          });
        }
      });
    }

    const doneTaskIds = new Set(doneTasksFromList ? doneTasksFromList.map(t => String(t.task_id || '')).filter(Boolean) : []);
    const unassignedReadyCount = countableTasks
      ? countableTasks.filter(t => {
        const st = String(t.status || '').trim().toLowerCase();
        if (st !== 'queued' && st !== 'requeued') return false;
        if (String(t.assignee_id || '').trim()) return false;
        const startAt = hmFiniteNonNeg(t.start_at);
        if (startAt !== null && startAt > nowMs) return false;
        const deps = Array.isArray(t.depends_on)
          ? t.depends_on
          : (Array.isArray(t.blocked_by) ? t.blocked_by : []);
        if (deps.some(d => d && !doneTaskIds.has(String(d)))) return false;
        return true;
      }).length
      : null;

    // ---------------------------------------------------------
    // 5. 확인할 일 queue (exact priority order 1..6, top 5)
    // ---------------------------------------------------------
    const queue = [];
    const seenKeys = new Set();
    const linkedBlockedThreadIds = new Set();
    const sevRank = s => {
      const k = String(s || '').toLowerCase();
      if (k === 'critical' || k === 'danger') return 0;
      if (k === 'warn' || k === 'high') return 1;
      return 2;
    };
    const pushItem = entry => {
      if (!entry || !entry.key || seenKeys.has(entry.key)) return;
      seenKeys.add(entry.key);
      queue.push(entry);
    };

    // Pass A: Hub unified inbox items
    if (scopedInbox) {
      scopedInbox.forEach(it => {
        const kind = String(it.kind || '').trim().toLowerCase();
        const meta = (it.meta && typeof it.meta === 'object') ? it.meta : {};
        const tid = String(it.task_id || meta.task_id || (kind !== 'thread' && kind !== 'area_approval' ? it.ref_id || '' : '')).trim();
        const thrId = String(it.thread_id || meta.thread_id || (kind === 'thread' ? it.ref_id || '' : '')).trim();
        const aid = String(it.area_id || meta.area_id || (kind === 'area_approval' ? it.ref_id || '' : '')).trim();
        const createdAt = hmFiniteNonNeg(it.created_at) ?? 0;
        const projId = String(it.project_id || meta.project_id || scopePid || '').trim();

        if (kind === 'blocked_task') {
          if (thrId) linkedBlockedThreadIds.add(thrId);
          if (Array.isArray(it.linked_thread_ids)) it.linked_thread_ids.forEach(x => linkedBlockedThreadIds.add(String(x)));
          const blkReason = String(it.block_reason || meta.block_reason || '').trim();
          const reason = hmReasonSentence(
            blkReason || it.subtitle,
            '진행이 막혀 있어 이유를 확인하고 풀어 줘야 해요.'
          );
          pushItem({
            key: tid ? `task:${tid}` : `inbox:${it.id}`,
            category: 'blocked',
            priority: 1,
            severityRank: sevRank(it.severity || 'danger'),
            createdAt,
            kindLabel: '막힘',
            tone: 'danger',
            title: hmCleanTitle(meta.task_title || it.title, tid || '막힌 할일'),
            reason,
            targetType: 'task',
            targetId: tid || String(it.ref_id || ''),
            projectId: projId || null,
            actions: [
              { action: 'unblock', label: '풀어 주기', primary: true, targetType: 'task', targetId: tid || String(it.ref_id || ''), inboxKind: kind },
            ],
          });
        } else if (kind === 'member_check' || kind === 'merge_pr' || kind === 'unattributed_check') {
          const isPr = kind === 'merge_pr';
          const reason = hmReasonSentence(
            it.subtitle,
            isPr ? 'PR 병합 전 확인과 마감이 필요해요.' : '결과를 확인하고 마감할지 정해 주세요.'
          );
          pushItem({
            key: tid ? `task:${tid}` : `inbox:${it.id}`,
            category: 'verifying',
            priority: 2,
            severityRank: sevRank(it.severity || 'warn'),
            createdAt,
            kindLabel: '확인 대기',
            tone: 'warn',
            title: hmCleanTitle(meta.task_title || it.title, tid || '확인 대기 할일'),
            reason,
            targetType: isPr ? 'inflight' : 'task',
            targetId: tid || String(it.ref_id || ''),
            projectId: projId || null,
            actions: [
              { action: 'close', label: '마감하기', primary: true, targetType: 'task', targetId: tid || String(it.ref_id || ''), inboxKind: kind },
              { action: 'inspect', label: '확인하기', primary: false, targetType: isPr ? 'inflight' : 'task', targetId: tid || String(it.ref_id || ''), inboxKind: kind },
            ],
          });
        } else if (kind === 'thread') {
          if (thrId && linkedBlockedThreadIds.has(thrId)) return;
          pushItem({
            key: thrId ? `thread:${thrId}` : `inbox:${it.id}`,
            category: 'decision',
            priority: 4,
            severityRank: sevRank(it.severity || 'warn'),
            createdAt,
            kindLabel: '결정 필요',
            tone: 'warn',
            title: hmCleanTitle(it.title, thrId || '결정 안건'),
            reason: hmReasonSentence(it.subtitle, '사람의 결정이 있어야 다음 단계로 가요.'),
            targetType: 'thread',
            targetId: thrId || String(it.ref_id || ''),
            projectId: projId || null,
            actions: [
              { action: 'decide', label: '정하기', primary: true, targetType: 'thread', targetId: thrId || String(it.ref_id || ''), inboxKind: kind },
            ],
          });
        } else if (kind === 'area_approval' || kind === 'task_proposal') {
          const isArea = kind === 'area_approval';
          const targetType = isArea ? 'area' : 'task';
          const targetId = isArea ? (aid || String(it.ref_id || '')) : (tid || String(it.ref_id || ''));
          pushItem({
            key: `${targetType}:${targetId || it.id}`,
            category: 'approval',
            priority: 5,
            severityRank: sevRank(it.severity || 'info'),
            createdAt,
            kindLabel: '승인 대기',
            tone: 'info',
            title: hmCleanTitle(isArea ? (it.area_name || it.title) : (meta.task_title || it.title), targetId || '승인 요청'),
            reason: hmReasonSentence(
              it.subtitle,
              isArea ? '영역 경계를 승인해야 작업을 이어갈 수 있어요.' : '제안된 할일을 승인하면 진행 목록에 올라가요.'
            ),
            targetType,
            targetId,
            projectId: projId || null,
            actions: [
              { action: 'approve', label: '승인하기', primary: true, targetType, targetId, inboxKind: kind },
            ],
          });
        } else if (kind === 'check_task') {
          pushItem({
            key: tid ? `task:${tid}` : `inbox:${it.id}`,
            category: 'waiting_verify',
            priority: 6,
            severityRank: sevRank(it.severity || 'warn'),
            createdAt,
            kindLabel: '검증 대기',
            tone: 'muted',
            title: hmCleanTitle(meta.task_title || it.title, tid || '검증 대기'),
            reason: hmReasonSentence(it.subtitle, '다른 에이전트의 검증을 기다리고 있어요.'),
            targetType: 'task',
            targetId: tid || String(it.ref_id || ''),
            projectId: projId || null,
            actions: [
              { action: 'view_task', label: '할일 보기', primary: false, targetType: 'task', targetId: tid || String(it.ref_id || ''), inboxKind: kind },
            ],
          });
        }
      });
    }

    // Pass B: Tasks not already covered by inbox
    // 1=blocked, 2=verified(확인 대기), 3=maybe_stuck(멈춘 것 같음), 5=pending proposal, 6=verifying(검증 대기)
    if (countableTasks) {
      countableTasks.forEach(t => {
        const tid = String(t.task_id || '').trim();
        if (!tid) return;
        const st = String(t.status || '').trim().toLowerCase();
        const createdAt = hmFiniteNonNeg(t.updated_at ?? t.created_at) ?? 0;
        const projId = String(t.project_id || scopePid || '').trim() || null;

        if (st === 'blocked') {
          const blkReason = String(t.block_reason || (t.meta && t.meta.block_reason) || '').trim();
          pushItem({
            key: `task:${tid}`,
            category: 'blocked',
            priority: 1,
            severityRank: 0,
            createdAt,
            kindLabel: '막힘',
            tone: 'danger',
            title: hmCleanTitle(t.title, tid),
            reason: hmReasonSentence(blkReason, '진행이 막혀 있어 이유를 확인하고 풀어 줘야 해요.'),
            targetType: 'task',
            targetId: tid,
            projectId: projId,
            actions: [
              { action: 'unblock', label: '풀어 주기', primary: true, targetType: 'task', targetId: tid },
            ],
          });
        } else if (st === 'verified') {
          pushItem({
            key: `task:${tid}`,
            category: 'verifying',
            priority: 2,
            severityRank: 1,
            createdAt,
            kindLabel: '확인 대기',
            tone: 'warn',
            title: hmCleanTitle(t.title, tid),
            reason: '검증이 끝났으니 확인하고 마감하면 완료돼요.',
            targetType: 'task',
            targetId: tid,
            projectId: projId,
            actions: [
              { action: 'close', label: '마감하기', primary: true, targetType: 'task', targetId: tid },
              { action: 'inspect', label: '확인하기', primary: false, targetType: 'task', targetId: tid },
            ],
          });
        } else if (effectiveTaskStuck(t)) {
          pushItem({
            key: `task:${tid}`,
            category: 'maybe_stuck',
            priority: 3,
            severityRank: 1,
            createdAt,
            kindLabel: '멈춘 것 같음',
            tone: 'warn',
            title: hmCleanTitle(t.title, tid),
            reason: hmStuckReason(t),
            targetType: 'task',
            targetId: tid,
            projectId: projId,
            actions: [
              { action: 'reassign', label: '다시 맡기기', primary: true, targetType: 'task', targetId: tid },
            ],
          });
        } else if (String(t.proposal_status || '').trim().toLowerCase() === 'pending') {
          pushItem({
            key: `task:${tid}`,
            category: 'approval',
            priority: 5,
            severityRank: 2,
            createdAt,
            kindLabel: '승인 대기',
            tone: 'info',
            title: hmCleanTitle(t.title, tid),
            reason: '제안된 할일을 승인하면 진행 목록에 올라가요.',
            targetType: 'task',
            targetId: tid,
            projectId: projId,
            actions: [
              { action: 'approve', label: '승인하기', primary: true, targetType: 'task', targetId: tid, inboxKind: 'task_proposal' },
            ],
          });
        } else if (st === 'verifying') {
          pushItem({
            key: `task:${tid}`,
            category: 'waiting_verify',
            priority: 6,
            severityRank: 2,
            createdAt,
            kindLabel: '검증 대기',
            tone: 'muted',
            title: hmCleanTitle(t.title, tid),
            reason: '다른 에이전트의 검증을 기다리고 있어요.',
            targetType: 'task',
            targetId: tid,
            projectId: projId,
            actions: [
              { action: 'view_task', label: '할일 보기', primary: false, targetType: 'task', targetId: tid },
            ],
          });
        }
      });
    }

    const filteredQueue = queue.filter(it => {
      if (it.category === 'decision' && it.targetId && linkedBlockedThreadIds.has(it.targetId)) return false;
      return true;
    });

    filteredQueue.sort((a, b) => {
      if (a.priority !== b.priority) return a.priority - b.priority;
      if (a.severityRank !== b.severityRank) return a.severityRank - b.severityRank;
      return b.createdAt - a.createdAt;
    });

    const topInbox = filteredQueue.slice(0, 5);
    const inboxOverflowCount = Math.max(0, filteredQueue.length - topInbox.length);

    // ---------------------------------------------------------
    // 6. 4 KPIs (never fabricate 0 or "정상" when data is null)
    // ---------------------------------------------------------
    const hubTotal = hmFiniteNonNeg(hubKpi && (hubKpi.total_tasks ?? hubKpi.total));
    const hubDone = hmFiniteNonNeg(hubKpi && (hubKpi.done_tasks ?? hubKpi.done));
    const hubPctRaw = hmFiniteNonNeg(hubKpi && hubKpi.pct);
    const totalTasks = hubTotal !== null ? Math.floor(hubTotal) : (countableTasks ? countableTasks.length : null);
    const doneTasks = hubDone !== null ? Math.floor(hubDone) : (doneTasksFromList ? doneTasksFromList.length : null);

    let pct = null;
    if (totalTasks !== null && totalTasks === 0) {
      pct = null;
    } else if (hubPctRaw !== null) {
      pct = Math.max(0, Math.min(100, Math.round(hubPctRaw)));
    } else if (totalTasks !== null && totalTasks > 0 && doneTasks !== null) {
      pct = Math.max(0, Math.min(100, Math.round((doneTasks / totalTasks) * 100)));
    }

    const progressSub = (totalTasks === null)
      ? '집계 없음'
      : (totalTasks === 0 ? '할일 없음' : `완료 ${doneTasks !== null ? doneTasks : '—'} / 전체 ${totalTasks}`);

    const hubLateRaw = hmFiniteNonNeg(hubKpi && hubKpi.late_milestones);
    const lateMilestones = hubLateRaw !== null
      ? Math.floor(hubLateRaw)
      : (lateEntries ? lateEntries.length : null);
    const hubAtRiskRaw = hmFiniteNonNeg(hubKpi && (hubKpi.at_risk_milestones ?? hubKpi.at_risk));
    const atRiskMilestones = hubAtRiskRaw !== null
      ? Math.floor(hubAtRiskRaw)
      : (atRiskEntries ? atRiskEntries.length : null);

    let lateSub = '집계 없음';
    if (lateMilestones !== null) {
      const parts = [];
      if (lateMilestones > 0) parts.push(`지연 ${lateMilestones}개`);
      if (atRiskMilestones !== null && atRiskMilestones > 0) parts.push(`위험 ${atRiskMilestones}개`);
      lateSub = parts.length ? parts.join(' · ') : '지연 없음';
    }

    // Unified inbox count matches hub overview.kpi.inbox_count / sidebar nav badge exactly
    const hubInboxRaw = hmFiniteNonNeg(hubKpi && hubKpi.inbox_count);
    const inboxCount = hubInboxRaw !== null
      ? Math.floor(hubInboxRaw)
      : (scopedInbox ? scopedInbox.length : null);
    const inboxSub = inboxCount === null
      ? '집계 없음'
      : (inboxCount === 0 ? '대기 없음' : '확인할 일 대기');

    const kpis = [
      {
        key: 'progress',
        label: '진척',
        value: pct,
        display: pct !== null ? `${pct}%` : '—',
        sub: progressSub,
        tone: 'default',
      },
      {
        key: 'late',
        label: '늦은 목표',
        value: lateMilestones,
        display: lateMilestones !== null ? `${lateMilestones}` : '—',
        sub: lateSub,
        tone: lateMilestones !== null && lateMilestones > 0 ? 'danger' : (atRiskMilestones !== null && atRiskMilestones > 0 ? 'warn' : 'default'),
      },
      {
        key: 'inbox',
        label: '확인할 일',
        value: inboxCount,
        display: inboxCount !== null ? `${inboxCount}` : '—',
        sub: inboxSub,
        tone: inboxCount !== null && inboxCount > 0 ? 'warn' : 'default',
      },
      {
        key: 'working',
        label: '일하는 중',
        value: workingActive,
        total: workingTotal,
        display: (workingActive !== null && workingTotal !== null) ? `${workingActive}/${workingTotal}` : '—',
        sub: workingSub,
        tone: 'default',
      },
    ];

    return {
      scopeProjectId: scopePid || null,
      status,
      kpis,
      kpiMap: {
        pct,
        doneTasks,
        totalTasks,
        lateMilestones,
        atRiskMilestones,
        inboxCount,
        liveWorking,
        workingActive,
        workingTotal,
      },
      possibleOverlaps,
      unassignedReadyCount,
      inboxItems: filteredQueue,
      topInbox,
      inboxOverflowCount,
      hasData: Boolean(scopedTasks && scopedMilestones),
      inboxHasData: Boolean(scopedInbox || hubInboxRaw !== null),
    };
  }

  if (typeof globalThis !== 'undefined') {
    globalThis.buildHomeModel = buildHomeModel;
  }
