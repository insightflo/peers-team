  // =========================================================
  // V024-HOME-STATUS: 순수 홈 모델 계산기 (DOM·state 비의존)
  // buildHomeModel({ tasks, milestones, devices, inbox, flow, projects, projectId, now })
  // =========================================================
  const HOME_DAY_MS = 86400000;
  const HOME_ONLINE_MS = 2 * 60 * 1000;
  const HOME_SLOW_MS = 10 * 60 * 1000;
  const HOME_ACTIVE_TASK_STATUSES = new Set(['dispatched', 'accepted', 'running', 'verifying']);
  const HOME_VALID_HEALTHS = new Set(['done', 'cancelled', 'no_date', 'late', 'at_risk', 'on_track', 'planned']);
  const HOME_VALID_PRESENCES = new Set(['online', 'slow', 'silent', 'never', 'revoked']);

  function hmLocalDayIndex(ms) {
    const d = new Date(ms);
    if (Number.isNaN(d.getTime())) return null;
    return Math.round(Date.UTC(d.getFullYear(), d.getMonth(), d.getDate()) / HOME_DAY_MS);
  }

  function hmDueCalendarMeta(dueMs, nowMs) {
    if (dueMs === null || !Number.isFinite(dueMs) || dueMs <= 0) return null;
    const dueDay = hmLocalDayIndex(dueMs);
    const nowDay = hmLocalDayIndex(nowMs);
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
    return { daysLeft: diff, daysOverdue: 0, isLate: false, isTodayPast: false, dueLabel: `${diff}일 남았어요`, dueBadge: `D-${diff}` };
  }

  function hmFormatWaitAge(createdAt, nowMs) {
    const ts = hmFiniteNonNeg(createdAt);
    if (ts === null || ts <= 0) return '';
    const diffMs = Math.max(0, nowMs - ts);
    const days = Math.floor(diffMs / HOME_DAY_MS);
    if (days >= 1) return `${days}일째 기다림`;
    const hours = Math.floor(diffMs / 3600000);
    if (hours >= 1) return `${hours}시간째 기다림`;
    const mins = Math.floor(diffMs / 60000);
    if (mins >= 1) return `${mins}분째 기다림`;
    return '방금 기다림';
  }

  function hmIsRawMetaSubtitle(raw) {
    const s = String(raw || '').trim();
    if (!s) return true;
    if (/^(?:decision|question|proposal|blocker|risk|area[-_ ]?violation|thread|task|member_check|merge_pr|check_task|unattributed_check)\s*[·|•-]\s*작성\s*:/i.test(s)) return true;
    if (/작성\s*:\s*(?:mcp-|peer-|claude-|codex-|cursor-)/i.test(s)) return true;
    if (/\b(?:mcp-[a-z0-9-]+|peer-[a-z0-9-]+)\b/i.test(s)) return true;
    return false;
  }

  function hmAssigneeLabel(t) {
    if (!t || typeof t !== 'object') return '현재 담당';
    const person = String(t.assignee_person || t.assignee_name || '').trim();
    const host = String(t.assignee_host || t.device_name || t.host_name || '').trim();
    const aid = String(t.assignee_id || '').trim();
    if (person && host && person !== host) return `${person} (${host})`;
    if (person) return person;
    if (host) return host;
    if (aid) return aid;
    return '현재 담당';
  }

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

  function hmHasPositivePrNumber(v) {
    if (v === null || v === undefined || v === '' || typeof v === 'boolean') return false;
    const n = Number(v);
    return Number.isFinite(n) && n > 0;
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
    const startMs = hmFiniteNonNeg(src.start_at);
    const hasStart = startMs !== null && startMs > 0;
    const isPreStart = hasStart && startMs > nowMs && st !== 'done' && st !== 'cancelled';
    const dueMs = hmFiniteNonNeg(src.due_at);
    const hasDue = dueMs !== null && dueMs > 0;
    const total = hmFiniteNonNeg(src.total_count) ?? (msTasks ? msTasks.length : null);
    const done = hmFiniteNonNeg(src.done_count) ?? (msTasks ? msTasks.filter(t => hmTaskDone(t.status)).length : null);
    const remaining = (total !== null && done !== null) ? Math.max(0, total - done) : null;
    const cal = hasDue ? hmDueCalendarMeta(dueMs, nowMs) : null;

    let health = HOME_VALID_HEALTHS.has(rawHealth) ? rawHealth : null;
    if (!health) {
      if (st === 'cancelled') health = 'cancelled';
      else if (st === 'done' || (total !== null && total > 0 && done === total)) health = 'done';
      else if (isPreStart && (done === null || done === 0)) health = 'planned';
      else if (st === 'at_risk') health = 'at_risk';
      else if (!hasDue) health = 'no_date';
      else if (cal.isLate && (remaining === null || remaining > 0 || total === 0)) health = 'late';
      else health = 'on_track';
    } else if (health === 'late' && total !== null && total > 0 && done === total) {
      health = 'done';
    } else if (health === 'late' && cal && !cal.isLate) {
      // Calendar date is still today or in the future — do not mark late via 24h division
      health = (isPreStart && (done === null || done === 0)) ? 'planned' : 'on_track';
    } else if (health === 'on_track' && cal && cal.isLate && (remaining === null || remaining > 0 || total === 0)) {
      health = 'late';
    } else if (health === 'on_track' && isPreStart && (done === null || done === 0)) {
      health = 'planned';
    }

    let daysLeft = cal ? cal.daysLeft : hmFiniteInt(src.days_left);
    let daysOverdue = cal ? cal.daysOverdue : hmFiniteNonNeg(src.days_overdue);
    const isTodayPast = Boolean(cal && cal.isTodayPast);
    const dueLabel = cal ? cal.dueLabel : '';
    const dueBadge = cal ? cal.dueBadge : '';
    return {
      health,
      daysLeft,
      daysOverdue,
      hasDue,
      dueMs: hasDue ? dueMs : null,
      hasStart,
      startMs: hasStart ? startMs : null,
      isPreStart: Boolean(isPreStart && health === 'planned'),
      isTodayPast,
      dueLabel,
      dueBadge,
      total,
      done,
      remaining,
    };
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
        const headline = top.meta.isTodayPast
          ? `${label} 목표는 오늘 마감이 지났어요`
          : ((days !== null && days > 0)
            ? `${label} 목표가 ${days}일 늦었어요`
            : `${label} 목표가 늦었어요`);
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
          const dayClause = top.meta.daysLeft === 0
            ? (top.meta.isTodayPast ? '오늘 마감이 지났는데' : '오늘까지인데')
            : (top.meta.daysLeft > 0
              ? `${top.meta.daysLeft}일 남았는데`
              : `${Math.abs(top.meta.daysLeft)}일 지났는데`);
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
        if (stuckTasks.length > 0) parts.push(`신호 없음 ${stuckTasks.length}개`);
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
        // Rule 7 — pre-start milestones must NOT show "순조로움"
        const incompleteMs = msEntries.filter(e => e.meta.health !== 'done');
        const startedMs = incompleteMs.filter(e => e.meta.health !== 'planned');
        const onlyPreStart = incompleteMs.length > 0 && startedMs.length === 0;
        const upcoming = incompleteMs
          .filter(e => e.meta.hasDue)
          .sort((a, b) => a.meta.dueMs - b.meta.dueMs);
        const nextMs = upcoming[0] || null;
        let subtext = '';
        if (nextMs) {
          const nextLabel = hmMilestoneLabel(nextMs.m, scopePid, projectMap);
          const dateTxt = hmFormatDueDate(nextMs.meta.dueMs, nowMs);
          const dTag = nextMs.meta.dueBadge ? ` (${nextMs.meta.dueBadge})` : '';
          subtext = nextMs.meta.daysLeft === 0 && !nextMs.meta.isTodayPast
            ? `다음 목표: ${nextLabel} · 오늘까지예요`
            : `다음 목표: ${nextLabel} · ${dateTxt}${dTag}`;
        }
        status = {
          tone: onlyPreStart ? 'muted' : 'ok',
          rule: 7,
          headline: onlyPreStart ? '시작 전 목표가 있어요' : '순조로워요',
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

    // Build downstream waiting task counts for blocked-task sorting & human-readable reasons
    const taskById = new Map();
    if (countableTasks) {
      countableTasks.forEach(t => {
        const tid = String(t.task_id || '').trim();
        if (tid) taskById.set(tid, t);
      });
    }
    const waitingSetByTaskId = new Map();
    const addWaiting = (blockerId, waiterId) => {
      const b = String(blockerId || '').trim();
      const w = String(waiterId || '').trim();
      if (!b || !w || b === w) return;
      if (!waitingSetByTaskId.has(b)) waitingSetByTaskId.set(b, new Set());
      waitingSetByTaskId.get(b).add(w);
    };
    if (countableTasks) {
      countableTasks.forEach(t => {
        if (hmTaskDone(t.status)) return;
        const waiterId = String(t.task_id || '').trim();
        const deps = Array.isArray(t.depends_on)
          ? t.depends_on
          : (Array.isArray(t.blocked_by) ? t.blocked_by : []);
        deps.forEach(dep => addWaiting(dep, waiterId));
      });
    }
    if (scopedMilestones) {
      scopedMilestones.forEach(m => {
        const blist = Array.isArray(m && m.bottlenecks) ? m.bottlenecks : [];
        blist.forEach(b => {
          const bid = String((b && b.task_id) || '').trim();
          hmWaitingIds(b).forEach(wid => addWaiting(bid, wid));
        });
      });
    }
    const waitingCountFor = (tid, explicitVal) => {
      const setSz = tid && waitingSetByTaskId.has(tid) ? waitingSetByTaskId.get(tid).size : 0;
      const exp = hmFiniteNonNeg(explicitVal);
      return Math.max(setSz, exp !== null ? Math.floor(exp) : 0);
    };

    const humanRowReason = (rawSub, createdAt, fallback) => {
      if (!hmIsRawMetaSubtitle(rawSub)) return hmReasonSentence(rawSub, fallback);
      const waitTxt = hmFormatWaitAge(createdAt, nowMs);
      return waitTxt || fallback;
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
        const linkedTask = tid ? taskById.get(tid) : null;

        if (kind === 'blocked_task') {
          if (thrId) linkedBlockedThreadIds.add(thrId);
          if (Array.isArray(it.linked_thread_ids)) it.linked_thread_ids.forEach(x => linkedBlockedThreadIds.add(String(x)));
          const wCnt = waitingCountFor(tid, it.waiting_count ?? meta.waiting_count);
          const blkReason = String(it.block_reason || meta.block_reason || '').trim();
          const waitTxt = hmFormatWaitAge(createdAt, nowMs);
          let reason;
          if (wCnt > 0) {
            reason = `${wCnt}개 할일이 막혀 있음`;
          } else if (blkReason && !hmIsRawMetaSubtitle(blkReason)) {
            reason = hmReasonSentence(blkReason, waitTxt || '진행이 막혀 있어 이유를 확인하고 풀어 줘야 해요.');
          } else {
            reason = humanRowReason(it.subtitle, createdAt, '진행이 막혀 있어 이유를 확인하고 풀어 줘야 해요.');
          }
          pushItem({
            key: tid ? `task:${tid}` : `inbox:${it.id}`,
            category: 'blocked',
            priority: 1,
            severityRank: sevRank(it.severity || 'danger'),
            waitingCount: wCnt,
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
          const isMemberCheck = kind === 'member_check';
          const hasPr = hmHasPositivePrNumber(it.pr_number)
            || hmHasPositivePrNumber(meta.pr_number)
            || Boolean(linkedTask && hmHasPositivePrNumber(linkedTask.pr_number));
          const isVerified = Boolean(linkedTask && String(linkedTask.status || '').trim().toLowerCase() === 'verified');
          const canOneClickClose = !isMemberCheck && !hasPr && isVerified;
          const inspectTarget = hasPr ? 'inflight' : 'task';
          const reason = humanRowReason(
            it.subtitle,
            createdAt,
            hasPr ? 'PR 병합 전 내용을 확인해 주세요.' : '결과를 확인한 뒤 마감해 주세요.'
          );
          pushItem({
            key: tid ? `task:${tid}` : `inbox:${it.id}`,
            category: 'verifying',
            priority: 2,
            severityRank: sevRank(it.severity || 'warn'),
            waitingCount: 0,
            createdAt,
            kindLabel: '확인 대기',
            tone: 'warn',
            title: hmCleanTitle(meta.task_title || it.title, tid || '확인 대기 할일'),
            reason,
            targetType: inspectTarget,
            targetId: tid || String(it.ref_id || ''),
            projectId: projId || null,
            actions: canOneClickClose
              ? [
                { action: 'close', label: '마감하기', primary: true, targetType: 'task', targetId: tid || String(it.ref_id || ''), inboxKind: kind },
                { action: 'inspect', label: '확인하기', primary: false, targetType: inspectTarget, targetId: tid || String(it.ref_id || ''), inboxKind: kind },
              ]
              : [
                { action: 'inspect', label: '확인하기', primary: true, targetType: inspectTarget, targetId: tid || String(it.ref_id || ''), inboxKind: kind },
              ],
          });
        } else if (kind === 'thread') {
          if (thrId && linkedBlockedThreadIds.has(thrId)) return;
          pushItem({
            key: thrId ? `thread:${thrId}` : `inbox:${it.id}`,
            category: 'decision',
            priority: 4,
            severityRank: sevRank(it.severity || 'warn'),
            waitingCount: 0,
            createdAt,
            kindLabel: '결정 필요',
            tone: 'warn',
            title: hmCleanTitle(it.title, thrId || '결정 안건'),
            reason: humanRowReason(it.subtitle, createdAt, '사람의 결정이 있어야 다음 단계로 가요.'),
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
            waitingCount: 0,
            createdAt,
            kindLabel: '승인 대기',
            tone: 'info',
            title: hmCleanTitle(isArea ? (it.area_name || it.title) : (meta.task_title || it.title), targetId || '승인 요청'),
            reason: humanRowReason(
              it.subtitle,
              createdAt,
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
            waitingCount: 0,
            createdAt,
            kindLabel: '검증 기다림',
            tone: 'muted',
            title: hmCleanTitle(meta.task_title || it.title, tid || '검증 기다림'),
            reason: humanRowReason(it.subtitle, createdAt, '다른 에이전트의 검증을 기다리고 있어요.'),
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
    // 1=blocked, 2=verified(확인 대기), 3=maybe_stuck(신호 없음), 5=pending proposal, 6=verifying(검증 기다림)
    if (countableTasks) {
      countableTasks.forEach(t => {
        const tid = String(t.task_id || '').trim();
        if (!tid) return;
        const st = String(t.status || '').trim().toLowerCase();
        const createdAt = hmFiniteNonNeg(t.updated_at ?? t.created_at) ?? 0;
        const projId = String(t.project_id || scopePid || '').trim() || null;

        if (st === 'blocked') {
          const wCnt = waitingCountFor(tid, t.waiting_count);
          const blkReason = String(t.block_reason || (t.meta && t.meta.block_reason) || '').trim();
          const waitTxt = hmFormatWaitAge(createdAt, nowMs);
          const reason = wCnt > 0
            ? `${wCnt}개 할일이 막혀 있음`
            : (blkReason && !hmIsRawMetaSubtitle(blkReason)
              ? hmReasonSentence(blkReason, waitTxt || '진행이 막혀 있어 이유를 확인하고 풀어 줘야 해요.')
              : (waitTxt || '진행이 막혀 있어 이유를 확인하고 풀어 줘야 해요.'));
          pushItem({
            key: `task:${tid}`,
            category: 'blocked',
            priority: 1,
            severityRank: 0,
            waitingCount: wCnt,
            createdAt,
            kindLabel: '막힘',
            tone: 'danger',
            title: hmCleanTitle(t.title, tid),
            reason,
            targetType: 'task',
            targetId: tid,
            projectId: projId,
            actions: [
              { action: 'unblock', label: '풀어 주기', primary: true, targetType: 'task', targetId: tid },
            ],
          });
        } else if (st === 'verified') {
          const hasPr = hmHasPositivePrNumber(t.pr_number);
          const isMemberCheck = Boolean(
            t.member_check
            || String(t.verify_kind || '').trim().toLowerCase() === 'member_check'
            || String(t.verification_kind || '').trim().toLowerCase() === 'member_check'
          );
          const canOneClickClose = !hasPr && !isMemberCheck;
          pushItem({
            key: `task:${tid}`,
            category: 'verifying',
            priority: 2,
            severityRank: 1,
            waitingCount: 0,
            createdAt,
            kindLabel: '확인 대기',
            tone: 'warn',
            title: hmCleanTitle(t.title, tid),
            reason: hasPr ? 'PR이 붙어 있어 내용을 확인한 뒤 마감해 주세요.' : '검증이 끝났으니 확인하고 마감하면 완료돼요.',
            targetType: 'task',
            targetId: tid,
            projectId: projId,
            actions: canOneClickClose
              ? [
                { action: 'close', label: '마감하기', primary: true, targetType: 'task', targetId: tid },
                { action: 'inspect', label: '확인하기', primary: false, targetType: 'task', targetId: tid },
              ]
              : [
                { action: 'inspect', label: '확인하기', primary: true, targetType: 'task', targetId: tid },
              ],
          });
        } else if (effectiveTaskStuck(t)) {
          pushItem({
            key: `task:${tid}`,
            category: 'maybe_stuck',
            priority: 3,
            severityRank: 1,
            waitingCount: 0,
            createdAt,
            kindLabel: '신호 없음',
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
            waitingCount: 0,
            createdAt,
            kindLabel: '승인 대기',
            tone: 'info',
            title: hmCleanTitle(t.title, tid),
            reason: hmFormatWaitAge(createdAt, nowMs) || '제안된 할일을 승인하면 진행 목록에 올라가요.',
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
            waitingCount: 0,
            createdAt,
            kindLabel: '검증 기다림',
            tone: 'muted',
            title: hmCleanTitle(t.title, tid),
            reason: hmFormatWaitAge(createdAt, nowMs) || '다른 에이전트의 검증을 기다리고 있어요.',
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

    const sortOldestFirst = (a, b) => {
      const ta = a.createdAt > 0 ? a.createdAt : Number.MAX_SAFE_INTEGER;
      const tb = b.createdAt > 0 ? b.createdAt : Number.MAX_SAFE_INTEGER;
      return ta - tb;
    };
    filteredQueue.sort((a, b) => {
      if (a.priority !== b.priority) return a.priority - b.priority;
      if (a.priority === 1) {
        const wa = a.waitingCount || 0;
        const wb = b.waitingCount || 0;
        if (wb !== wa) return wb - wa;
        return sortOldestFirst(a, b);
      }
      const ageDiff = sortOldestFirst(a, b);
      if (ageDiff !== 0) return ageDiff;
      return a.severityRank - b.severityRank;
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
    if (lateEntries && lateEntries.length > 0) {
      const sortedLate = lateEntries.slice().sort((a, b) => {
        const od = (b.meta.daysOverdue || 0) - (a.meta.daysOverdue || 0);
        if (od !== 0) return od;
        return (a.meta.dueMs || Number.MAX_SAFE_INTEGER) - (b.meta.dueMs || Number.MAX_SAFE_INTEGER);
      });
      const topLate = sortedLate[0];
      const lbl = hmMilestoneLabel(topLate.m, scopePid, projectMap);
      const delayTxt = topLate.meta.isTodayPast
        ? '오늘 마감 지남'
        : (topLate.meta.daysOverdue > 0 ? `${topLate.meta.daysOverdue}일 늦음` : '늦음');
      lateSub = sortedLate.length > 1
        ? `${lbl} · ${delayTxt} 외 ${sortedLate.length - 1}개`
        : `${lbl} · ${delayTxt}`;
    } else if (atRiskEntries && atRiskEntries.length > 0) {
      const topRisk = hmSortMilestones(atRiskEntries)[0];
      const lbl = hmMilestoneLabel(topRisk.m, scopePid, projectMap);
      lateSub = atRiskEntries.length > 1
        ? `${lbl} · 늦어질 수 있음 외 ${atRiskEntries.length - 1}개`
        : `${lbl} · 늦어질 수 있음`;
    } else if (lateMilestones !== null) {
      if (lateMilestones > 0) lateSub = `늦음 ${lateMilestones}개`;
      else if (atRiskMilestones !== null && atRiskMilestones > 0) lateSub = `위험 ${atRiskMilestones}개`;
      else lateSub = '늦은 목표 없음';
    }

    // Unified inbox count matches the rendered queue & sidebar badge exactly
    const hubInboxRaw = hmFiniteNonNeg(hubKpi && hubKpi.inbox_count);
    const inboxCount = (scopedInbox || countableTasks)
      ? filteredQueue.length
      : (hubInboxRaw !== null ? Math.floor(hubInboxRaw) : null);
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
      inboxHasData: Boolean(scopedInbox || countableTasks || hubInboxRaw !== null),
    };
  }

  if (typeof globalThis !== 'undefined') {
    globalThis.buildHomeModel = buildHomeModel;
    globalThis.hmDueCalendarMeta = hmDueCalendarMeta;
    globalThis.hmAssigneeLabel = hmAssigneeLabel;
  }
