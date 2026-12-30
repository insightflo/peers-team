  // =========================================================
  // V024-HOME-STATUS: 순수 홈 모델 계산기 (DOM·state 비의존)
  // buildHomeModel({ tasks, milestones, devices, inbox, flow, projects, areas, people, projectId, now })
  // =========================================================
  const HOME_DAY_MS = 86400000;
  const HOME_ONLINE_MS = 2 * 60 * 1000;
  const HOME_SLOW_MS = 10 * 60 * 1000;
  const HOME_ACTIVE_TASK_STATUSES = new Set(['dispatched', 'accepted', 'running', 'verifying']);
  const HOME_OVERLAP_STATUSES = new Set(['running', 'dispatched', 'accepted']);
  const HOME_VALID_HEALTHS = new Set(['done', 'cancelled', 'no_date', 'late', 'at_risk', 'on_track', 'planned']);
  const HOME_VALID_PRESENCES = new Set(['online', 'slow', 'silent', 'never', 'revoked']);
  const HOME_HEALTH_ORDER = { late: 0, at_risk: 1, on_track: 2, planned: 3, no_date: 4, done: 5 };
  const HOME_HEALTH_LABEL = {
    late: '늦음',
    at_risk: '늦어질 수 있음',
    on_track: '순조로움',
    planned: '시작 전',
    no_date: '마감 없음',
    done: '끝남',
  };
  const HOME_PARTICIPANT_STATUS_ORDER = {
    '신호 없음': 0,
    '막힘': 1,
    '검증 기다림': 2,
    '일하는 중': 3,
    '쉬는 중': 4,
  };
  const HOME_PARTICIPANT_STATUS_KEYS = ['신호 없음', '막힘', '검증 기다림', '일하는 중', '쉬는 중'];

  function deriveParticipantStatus(participant, tasks) {
    const p = participant && typeof participant === 'object' ? participant : {};
    const list = Array.isArray(tasks) ? tasks : [];
    const activeTasks = list.filter(t => t && !hmTaskDone(t.status) && !hmTaskCancelled(t.status));
    if (activeTasks.length === 0) {
      return { statusLabel: '쉬는 중', statusTone: 'muted' };
    }
    const isHuman = p.kind === 'human';
    const pres = String(p.presence || '').trim().toLowerCase();
    const isSilentDev = !isHuman && (pres === 'silent' || pres === 'never' || Boolean(p.deviceSilent));
    const hasStuckTask = !isHuman && activeTasks.some(t => {
      const st = String(t.status || '').trim().toLowerCase();
      if (st === 'blocked' || st === 'verified') return false;
      return Boolean(t._stuck || hmTaskMaybeStuck(t));
    });
    // 1. Has assigned active task AND device is silent -> "신호 없음"
    if (isSilentDev || hasStuckTask) {
      return { statusLabel: '신호 없음', statusTone: 'warn' };
    }
    // 2. Has accepted or running task -> "일하는 중"
    const hasAcceptedOrRunning = activeTasks.some(t => {
      const st = String(t.status || '').trim().toLowerCase();
      return st === 'accepted' || st === 'running';
    });
    if (hasAcceptedOrRunning) {
      return { statusLabel: '일하는 중', statusTone: 'ok' };
    }
    // 3. Has ONLY blocked tasks (or blocked without accepted/running) -> "막힘"
    const hasBlocked = activeTasks.some(t => String(t.status || '').trim().toLowerCase() === 'blocked');
    const allBlocked = activeTasks.every(t => String(t.status || '').trim().toLowerCase() === 'blocked');
    if (allBlocked || hasBlocked) {
      return { statusLabel: '막힘', statusTone: 'danger' };
    }
    // 4. Has ONLY verifying or verified tasks (or verifying/verified without accepted/running/blocked) -> "검증 기다림"
    const hasVerify = activeTasks.some(t => {
      const st = String(t.status || '').trim().toLowerCase();
      return st === 'verifying' || st === 'verified';
    });
    const allVerify = activeTasks.every(t => {
      const st = String(t.status || '').trim().toLowerCase();
      return st === 'verifying' || st === 'verified';
    });
    if (allVerify || hasVerify) {
      return { statusLabel: '검증 기다림', statusTone: 'info' };
    }
    // 5. No active runnable task (e.g. only queued/idle) -> "쉬는 중"
    return { statusLabel: '쉬는 중', statusTone: 'muted' };
  }
  const HOME_WORK_STATUS_RANK = {
    running: 0,
    blocked: 1,
    verifying: 2,
    verified: 3,
    accepted: 4,
    dispatched: 5,
    queued: 6,
    requeued: 7,
  };

  function hmLocalDayIndex(ms) {
    const d = new Date(ms);
    if (Number.isNaN(d.getTime())) return null;
    return Math.round(Date.UTC(d.getFullYear(), d.getMonth(), d.getDate()) / HOME_DAY_MS);
  }

  function hmFormatExactDateTime(ms) {
    if (typeof formatExactDateTimeKo === 'function') return formatExactDateTimeKo(ms);
    const n = Number(ms);
    if (!Number.isFinite(n) || n <= 0) return '';
    const d = new Date(n);
    if (Number.isNaN(d.getTime())) return '';
    const y = d.getFullYear();
    const m = String(d.getMonth() + 1).padStart(2, '0');
    const day = String(d.getDate()).padStart(2, '0');
    const hh = String(d.getHours()).padStart(2, '0');
    const mm = String(d.getMinutes()).padStart(2, '0');
    return `${y}-${m}-${day} ${hh}:${mm}`;
  }

  function hmFormatElapsedKo(val, unit = 'ms') {
    if (typeof formatElapsedKo === 'function') return formatElapsedKo(val, unit);
    const n = Number(val);
    if (!Number.isFinite(n)) return '';
    const ms = unit === 'minutes' ? Math.max(0, n) * 60000 : Math.max(0, n);
    const mins = Math.floor(ms / 60000);
    if (mins < 1) return '방금';
    if (mins < 60) return `${mins}분`;
    const hrs = Math.floor(mins / 60);
    if (hrs < 24) return `${hrs}시간`;
    return `${Math.floor(hrs / 24)}일`;
  }

  function hmFormatDueKo(dueMs, nowMs) {
    if (typeof formatDueKo === 'function') return formatDueKo(dueMs, nowMs);
    if (dueMs === null || !Number.isFinite(dueMs) || dueMs <= 0) return '';
    const dueDay = hmLocalDayIndex(dueMs);
    const nowDay = hmLocalDayIndex(nowMs);
    if (dueDay === null || nowDay === null) return '';
    const diff = dueDay - nowDay;
    if (diff === 0) return '오늘';
    if (diff === 1) return '내일';
    if (diff >= 2 && diff <= 7) return `${diff}일 남음`;
    if (diff > 7) {
      const d = new Date(dueMs);
      return `${d.getMonth() + 1}월 ${d.getDate()}일`;
    }
    if (diff === -1) return '어제 마감';
    return `${Math.abs(diff)}일 지남`;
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
    const badge = hmFormatDueKo(dueMs, nowMs);
    return { daysLeft: diff, daysOverdue: 0, isLate: false, isTodayPast: false, dueLabel: diff === 1 ? '내일까지예요' : `${diff}일 남았어요`, dueBadge: badge };
  }

  function hmFormatWaitAge(createdAt, nowMs) {
    const ts = hmFiniteNonNeg(createdAt);
    if (ts === null || ts <= 0) return '';
    const el = hmFormatElapsedKo(Math.max(0, nowMs - ts), 'ms');
    if (!el || el === '방금') return '방금 기다림';
    return `${el}째 기다림`;
  }

  function hmIsRawMetaSubtitle(raw) {
    const s = String(raw || '').trim();
    if (!s) return true;
    if (/^(?:decision|question|proposal|blocker|risk|area[-_ ]?violation|thread|task|member_check|merge_pr|check_task|unattributed_check|stalled_assignment|link_unconfirmed|link_conflict)\s*[·|•-]\s*작성\s*:/i.test(s)) return true;
    if (/작성\s*:\s*(?:mcp-|peer-|claude-|codex-|cursor-)/i.test(s)) return true;
    if (/\b(?:mcp-[a-z0-9-]+|peer-[a-z0-9-]+)\b/i.test(s)) return true;
    if (/(?:^|[\s·|])scope\s*:/i.test(s)) return true;
    if (/\bmode\s*:\s*(?:two_tier|one_tier|strict|auto|manual|[a-z0-9_-]+)\b/i.test(s)) return true;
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

  function hmParseTsMs(v) {
    if (v === null || v === undefined || v === '' || typeof v === 'boolean') return null;
    if (typeof v === 'number' && Number.isFinite(v)) {
      if (v <= 0) return null;
      return v < 1e12 ? v * 1000 : v;
    }
    if (typeof v === 'string') {
      const s = v.trim();
      if (!s) return null;
      if (/^\d+$/.test(s)) {
        const n = Number(s);
        if (!Number.isFinite(n) || n <= 0) return null;
        return n < 1e12 ? n * 1000 : n;
      }
      const parsed = Date.parse(s);
      return Number.isFinite(parsed) && parsed > 0 ? parsed : null;
    }
    return null;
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

  function hmTaskUnapprovedProposal(t) {
    if (!t || typeof t !== 'object') return false;
    if (t.pending_approval === true) return true;
    if (String(t.proposal_status || '').trim().toLowerCase() === 'pending') return true;
    const proposer = String(t.proposed_by_person_id || '').trim();
    if (!proposer) return false;
    const approvedAt = t.approved_at;
    const isApproved = approvedAt !== null && approvedAt !== undefined && approvedAt !== '' && Number.isFinite(Number(approvedAt));
    return !isApproved;
  }

  function hmGetRejectedAreasMap(explicit) {
    if (explicit && typeof explicit === 'object') return explicit;
    try {
      if (typeof localStorage !== 'undefined' && localStorage) {
        const raw = localStorage.getItem('pt.areas.rejected');
        if (!raw) return {};
        const parsed = JSON.parse(raw);
        return (parsed && typeof parsed === 'object' && !Array.isArray(parsed)) ? parsed : {};
      }
    } catch {}
    return {};
  }

  function hmGetAreaRejection(area, rejectedMap) {
    if (area && (area.rejected_at || area.rejected_by)) {
      return {
        reason: String(area.rejected_reason || '').trim(),
        at: area.rejected_at ?? null,
        by: area.rejected_by ?? null,
        source: 'server',
      };
    }
    const id = area && area.area_id ? String(area.area_id).trim() : '';
    if (id && rejectedMap && typeof rejectedMap === 'object' && Object.prototype.hasOwnProperty.call(rejectedMap, id) && rejectedMap[id]) {
      const entry = rejectedMap[id];
      return {
        reason: String((entry && entry.reason) || '').trim(),
        at: (entry && entry.at) ?? null,
        by: (entry && entry.by) ?? null,
        source: 'local',
      };
    }
    return null;
  }

  function hmIsAreaRejected(areaId, rejectedMap, areaObj) {
    if (areaObj && (areaObj.rejected_at || areaObj.rejected_by)) return true;
    const id = String(areaId || '').trim();
    if (!id || !rejectedMap || typeof rejectedMap !== 'object') return false;
    return Boolean(Object.prototype.hasOwnProperty.call(rejectedMap, id) && rejectedMap[id]);
  }

  function hmGetInboxSnoozedMap(explicit, nowMs = Date.now()) {
    let raw = null;
    if (explicit && typeof explicit === 'object' && !Array.isArray(explicit)) {
      raw = explicit;
    } else {
      try {
        if (typeof localStorage !== 'undefined' && localStorage) {
          const txt = localStorage.getItem('pt.inbox.snoozed');
          if (txt) raw = JSON.parse(txt);
        }
      } catch {}
    }
    const out = {};
    if (!raw || typeof raw !== 'object' || Array.isArray(raw)) return out;
    const now = Number.isFinite(Number(nowMs)) ? Number(nowMs) : Date.now();
    Object.keys(raw).forEach(k => {
      const exp = Number(raw[k]);
      if (k && Number.isFinite(exp) && exp > now) out[k] = exp;
    });
    return out;
  }

  function hmIsInboxSnoozed(key, snoozedMap, nowMs = Date.now()) {
    const k = String(key || '').trim();
    if (!k || !snoozedMap || typeof snoozedMap !== 'object') return false;
    const exp = Number(snoozedMap[k]);
    return Number.isFinite(exp) && exp > (Number.isFinite(Number(nowMs)) ? Number(nowMs) : Date.now());
  }

  function hmParseThreadShortOptions(thr) {
    if (!thr || typeof thr !== 'object') return [];
    let raw = thr.options_json ?? thr.options;
    if (typeof raw === 'string') {
      try { raw = JSON.parse(raw); } catch { raw = []; }
    }
    if (!Array.isArray(raw)) return [];
    return raw.map((o, idx) => {
      if (typeof o === 'string') {
        return { id: `opt${idx + 1}`, label: o.trim(), detail: '', recommended: false };
      }
      return {
        id: String((o && (o.id || o.option_id)) || `opt${idx + 1}`).trim(),
        label: String((o && (o.label || o.title || o.name)) || '').trim(),
        detail: String((o && (o.detail || o.effect || o.impact || o.description)) || '').trim(),
        recommended: Boolean(o && o.recommended),
      };
    }).filter(o => o.label);
  }

  function hmIsIrreversibleDecision(thr, options) {
    if (!thr || typeof thr !== 'object') return false;
    if (String(thr.severity || '').toLowerCase() === 'critical') return true;
    if (String(thr.merge_danger_door || '').toLowerCase() === 'one-way') return true;
    const irrRe = /(?:삭제|해지|배포|초기화|영구|되돌릴\s*수\s*없|파기|철회|delete|drop|reset|revoke|deploy|irreversible|one-way|force|destroy|purge)/i;
    if (irrRe.test(String(thr.title || ''))) return true;
    if (Array.isArray(options) && options.some(o => irrRe.test(`${o.label || ''} ${o.detail || ''}`))) return true;
    return false;
  }

  function hmFormatQuestionTitle(kind, cleanTitle, extra = {}) {
    const t = String(cleanTitle || '').trim();
    if (kind === 'area_approval') {
      return `새 영역 '${t || '새 영역'}'을 만들까요?`;
    }
    if (kind === 'blocked_task') {
      return `막힌 '${t || '막힌 할일'}'을 풀어 줄까요?`;
    }
    if (kind === 'member_check_me_done') {
      const mName = String(extra.memberName || '팀원').trim().replace(/님$/, '') || '팀원';
      return `${mName}님이 다 했다고 해요. 확인할까요?`;
    }
    if (kind === 'no_progress') {
      return `'${t || '할일'}'이 오래 소식이 없어요. 어떻게 할까요?`;
    }
    return t || '확인 필요';
  }

  function hmTaskCountable(t) {
    return Boolean(t && !hmTaskCancelled(t.status) && !hmTaskUnapprovedProposal(t));
  }

  function hmTaskIsHuman(t, humanIds) {
    if (!t || typeof t !== 'object') return false;
    if (String(t.assignee_kind || '').trim().toLowerCase() === 'human') return true;
    if (t.assignee_is_human === true) return true;
    if (String(t.assignee_person_id || '').trim()) return true;
    if (humanIds && humanIds.size > 0) {
      const aid = String(t.assignee_id || '').trim();
      if (aid && humanIds.has(aid)) return true;
    }
    return false;
  }

  function hmHasHangulBatchim(word) {
    const s = String(word || '').trim();
    if (!s) return false;
    const code = s.charCodeAt(s.length - 1);
    if (code >= 0xac00 && code <= 0xd7a3) return (code - 0xac00) % 28 !== 0;
    return false;
  }

  function hmJoinWithWaGwa(names) {
    const list = Array.isArray(names) ? names.filter(Boolean) : [];
    if (list.length === 0) return '';
    if (list.length === 1) return list[0];
    const head = list.slice(0, -1);
    const last = list[list.length - 1];
    const prev = head[head.length - 1];
    const particle = hmHasHangulBatchim(prev) ? '과' : '와';
    return `${head.join(', ')}${particle} ${last}`;
  }

  function hmFormatSignalAge(d, nowMs, presence) {
    if (presence === 'never') return '신호 없음';
    let ageMs = hmFiniteNonNeg(d && d.age_ms);
    if (ageMs === null) {
      const ts = hmFiniteNonNeg(d && d.last_seen_at);
      if (ts !== null && ts > 0) ageMs = Math.max(0, nowMs - ts);
    }
    if (ageMs === null) {
      const sm = hmFiniteNonNeg(d && d.silent_minutes);
      if (sm !== null) ageMs = sm * 60000;
    }
    if (ageMs === null) {
      return presence === 'online' ? '방금' : '신호 없음';
    }
    const el = hmFormatElapsedKo(ageMs, 'ms');
    return el === '방금' ? '방금' : `${el} 전`;
  }

  function hmTaskSegmentKey(st) {
    const s = String(st || '').trim().toLowerCase();
    if (s === 'done' || s === 'human_closed') return 'done';
    if (s === 'running' || s === 'dispatched' || s === 'accepted') return 'active';
    if (s === 'verifying' || s === 'verified') return 'verify';
    if (s === 'blocked') return 'blocked';
    return 'todo';
  }

  function hmLooksLikeRawHostId(str, hostId) {
    const s = String(str || '').trim();
    if (!s) return true;
    if (hostId && s === String(hostId).trim()) return true;
    return /^(?:dev|host|mac|win|lnx)-[a-f0-9]{8,}$/i.test(s) || /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i.test(s);
  }

  function hmNormalizeFlow(rawFlow) {
    if (!rawFlow || typeof rawFlow !== 'object' || !Array.isArray(rawFlow.days)) return null;
    const days = rawFlow.days
      .filter(d => d && typeof d === 'object')
      .map(d => {
        const total = Math.floor(hmFiniteNonNeg(d.total) ?? 0);
        const done = Math.floor(hmFiniteNonNeg(d.done) ?? 0);
        return {
          date: String(d.date || '').trim(),
          total,
          done,
          remaining: Math.max(0, total - done),
        };
      });
    const last7Raw = (rawFlow.last7 && typeof rawFlow.last7 === 'object') ? rawFlow.last7 : {};
    const last7Done = hmFiniteNonNeg(last7Raw.done);
    const last7Created = hmFiniteNonNeg(last7Raw.created);
    const maxVal = days.reduce((acc, d) => Math.max(acc, d.total, d.done), 0);
    const activeDayCount = days.filter(d => d.total > 0 || d.done > 0).length;
    const hasEnoughHistory = days.length >= 2 && activeDayCount >= 2;
    return {
      days,
      last7: {
        done: last7Done !== null ? Math.floor(last7Done) : null,
        created: last7Created !== null ? Math.floor(last7Created) : null,
      },
      maxVal,
      activeDayCount,
      latest: days.length > 0 ? days[days.length - 1] : null,
      hasPoints: days.length > 0,
      hasEnoughHistory,
    };
  }

  function hmTaskMaybeStuck(t) {
    if (!t || typeof t !== 'object') return false;
    if (hmTaskIsHuman(t)) return false;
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
    const mm = d.getMonth() + 1;
    const dd = d.getDate();
    return `${mm}월 ${dd}일`;
  }

  function hmMilestoneDueChange(m) {
    const list = Array.isArray(m && m.due_changes) ? m.due_changes : [];
    if (!list.length) return { count: 0, label: '' };
    const fmtMD = raw => {
      if (raw === null || raw === undefined || raw === '') return '';
      const n = Number(raw);
      const d = (Number.isFinite(n) && n > 0) ? new Date(n) : new Date(String(raw));
      if (Number.isNaN(d.getTime())) return '';
      return `${d.getMonth() + 1}월 ${d.getDate()}일`;
    };
    const first = list[0] || {};
    const last = list[list.length - 1] || {};
    const fromRaw = first.old_value ?? (m && m.first_due_at) ?? null;
    const toRaw = last.new_value ?? (m && m.due_at) ?? null;
    const fromLbl = fromRaw !== null && fromRaw !== undefined && fromRaw !== '' ? fmtMD(fromRaw) : '미정';
    const toLbl = toRaw !== null && toRaw !== undefined && toRaw !== '' ? fmtMD(toRaw) : '미정';
    if (!fromLbl || !toLbl) return { count: list.length, label: '' };
    const particle = toLbl === '미정' ? '으로' : '로';
    const countSuffix = list.length >= 2 ? ` (${list.length}회)` : '';
    return {
      count: list.length,
      label: `마감이 ${fromLbl}에서 ${toLbl}${particle} 바뀜${countSuffix}`,
    };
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
    const waitingTaskIds = hmWaitingIds(top);
    return {
      taskId: String(top.task_id || '').trim() || null,
      title: String(top.title || top.task_id || '').trim(),
      waitingCount: waitingTaskIds.length,
      waitingTaskIds,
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
    if (mins !== null) {
      const el = hmFormatElapsedKo(Math.floor(mins), 'minutes');
      return el === '방금' ? '방금 신호가 끊겼어요.' : `${el}째 신호가 없어요.`;
    }
    return '진행 신호가 끊겼어요.';
  }

  function hmTaskNoProgress(t) {
    if (!t || typeof t !== 'object') return false;
    if (hmTaskIsHuman(t)) return false;
    const st = String(t.status || '').trim().toLowerCase();
    if (st === 'blocked' || st === 'done' || st === 'human_closed' || st === 'cancelled' || st === 'verified') return false;
    return t.no_progress === true;
  }

  function hmNoProgressReason(t) {
    const explicit = String((t && t.no_progress_reason) || '').trim();
    if (explicit) return explicit;
    const mins = hmFiniteNonNeg(t && t.no_progress_minutes);
    if (mins !== null) {
      const el = hmFormatElapsedKo(Math.floor(mins), 'minutes');
      return el === '방금' ? '방금 소식 없음' : `${el}째 소식 없음`;
    }
    return '소식 없음';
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
    const flowModel = hmNormalizeFlow(rawFlow);
    const rawProjects = Array.isArray(opts.projects) ? opts.projects : [];
    const rawAreas = Array.isArray(opts.areas) ? opts.areas : [];
    const rawPeople = Array.isArray(opts.people) ? opts.people : [];
    const rawThreads = Array.isArray(opts.threads) ? opts.threads : [];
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
    const areaMap = new Map();
    rawAreas.forEach(a => {
      if (a && a.area_id) areaMap.set(String(a.area_id), String(a.name || a.area_name || a.area_id));
    });
    const peopleMap = new Map();
    const humanIds = new Set();
    rawPeople.forEach(p => {
      if (!p || typeof p !== 'object') return;
      if (String(p.status || '').trim().toLowerCase() === 'removed') return;
      const pid = String(p.person_id || p.id || '').trim();
      if (!pid) return;
      humanIds.add(pid);
      peopleMap.set(pid, p);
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
    const rejectedAreasMap = hmGetRejectedAreasMap(opts.rejectedAreas);
    const inboxSnoozedMap = hmGetInboxSnoozedMap(opts.snoozedInbox, nowMs);

    const countableTasks = scopedTasks ? scopedTasks.filter(t => hmTaskCountable(t)) : null;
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
      if (hmTaskIsHuman(t, humanIds)) return false;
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
          blockerTaskId: blocker ? blocker.taskId : null,
          blockerTitle: blocker ? blocker.title : null,
          waitingCount: blocker ? blocker.waitingCount : 0,
          waitingTaskIds: blocker ? blocker.waitingTaskIds : [],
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
            blockedTaskIds: blockedTasks.map(t => String(t.task_id || '')).filter(Boolean),
            stuckTaskIds: stuckTasks.map(t => String(t.task_id || '')).filter(Boolean),
          };
        } else {
          status = {
            tone: 'warn',
            rule: 3,
            headline: `멈춘 할일이 ${stalledCount}개 있어요`,
            subtext: parts.join(' · '),
            milestoneId: null,
            projectId: scopePid || null,
            blockedTaskIds: blockedTasks.map(t => String(t.task_id || '')).filter(Boolean),
            stuckTaskIds: stuckTasks.map(t => String(t.task_id || '')).filter(Boolean),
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
        // v0.2.8 item 10 / V026-NEW-PROJECT-IDLE-COPY: 신규 프로젝트나 최근 생성 작업만 있는 경우
        // "7일째 움직임이 없어요" 경고를 띄우지 않고 "아직 시작한 할일이 없어요"로 안내한다.
        const activeRemainingPids = new Set(
          remainingTasks.map(t => String((t && t.project_id) || '').trim()).filter(Boolean)
        );
        const scopedProjectsForAge = scopePid
          ? rawProjects.filter(p => p && String(p.project_id || '') === scopePid)
          : (activeRemainingPids.size > 0
            ? rawProjects.filter(p => p && activeRemainingPids.has(String(p.project_id || '')))
            : rawProjects.filter(Boolean));
        const projCreatedTimes = scopedProjectsForAge
          .map(p => hmParseTsMs(p && p.created_at))
          .filter(ts => ts !== null && ts > 0);
        const taskTimes = countableTasks
          .map(t => hmParseTsMs(t && (t.created_at ?? t.updated_at)))
          .filter(ts => ts !== null && ts > 0);
        const oldestProjCreated = projCreatedTimes.length > 0 ? Math.min(...projCreatedTimes) : null;
        const oldestTaskCreated = taskTimes.length > 0 ? Math.min(...taskTimes) : null;
        const isYoungProject = oldestProjCreated !== null
          ? (nowMs - oldestProjCreated) < 7 * HOME_DAY_MS
          : (oldestTaskCreated !== null && (nowMs - oldestTaskCreated) < 7 * HOME_DAY_MS);
        status = {
          tone: 'muted',
          rule: 5,
          headline: isYoungProject ? '아직 시작한 할일이 없어요' : '7일째 움직임이 없어요',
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
    // 4. PR 3: 목표 막대 다섯 칸 · 참여자 한 줄 · 겹칠 수 있어요 · 맡은 쪽 없는 할일
    // ---------------------------------------------------------
    const memberNameMap = new Map();
    if (liveDevices) {
      liveDevices.forEach(d => {
        (Array.isArray(d.members) ? d.members : []).forEach(m => {
          if (!m) return;
          const mLabel = String(m.display_name || m.name || m.peer_id || m.agent_id || '').trim();
          if (m.peer_id && mLabel) memberNameMap.set(String(m.peer_id), mLabel);
          if (m.agent_id && mLabel && !memberNameMap.has(String(m.agent_id))) {
            memberNameMap.set(String(m.agent_id), mLabel);
          }
        });
      });
    }

    const resolveTaskAreaName = t => {
      const explicit = String((t && t.area_name) || '').trim();
      if (explicit) return explicit;
      const aid = String((t && t.area_id) || '').trim();
      if (aid && areaMap.has(aid)) return areaMap.get(aid);
      return aid || '공통';
    };

    const resolveTaskAssigneeInfo = t => {
      if (!t || typeof t !== 'object') return null;
      if (hmTaskIsHuman(t, humanIds)) {
        const pid = String(t.assignee_person_id || t.assignee_id || '').trim();
        const person = pid ? peopleMap.get(pid) : null;
        const label = String(
          t.assignee_name
          || (person && (person.display_name || person.name))
          || (pid === 'owner' ? '대표' : pid)
        ).trim();
        if (!pid && !label) return null;
        return { key: `human:${pid || label}`, id: pid || label, label: label || pid, kind: 'human' };
      }
      const aid = String(t.assignee_id || '').trim();
      if (!aid) return null;
      const label = String(t.assignee_name || memberNameMap.get(aid) || aid).trim();
      return { key: `agent:${aid}`, id: aid, label: label || aid, kind: 'agent' };
    };

    // 4a. Milestones with 5-segment progress bar (sum invariant: done+active+verify+blocked+todo === total)
    const milestoneItems = msEntries
      ? msEntries
        .map(e => {
          const m = e.m;
          const mid = String(m.milestone_id || '').trim();
          const pid = String(m.project_id || scopePid || '').trim();
          const title = String(m.title || m.name || mid || '목표').trim();
          const label = hmMilestoneLabel(m, scopePid, projectMap);
          const projName = String(m.project_name || (pid && projectMap.get(pid)) || '').trim();
          const seg = { done: 0, active: 0, verify: 0, blocked: 0, todo: 0 };
          let total = 0;

          if (e.msTasks !== null) {
            e.msTasks.forEach(t => {
              const key = hmTaskSegmentKey(t.status);
              seg[key] += 1;
            });
            total = seg.done + seg.active + seg.verify + seg.blocked + seg.todo;
          } else {
            const hubTot = Math.floor(hmFiniteNonNeg(m.total_count) ?? 0);
            const hubDone = Math.min(hubTot, Math.floor(hmFiniteNonNeg(m.done_count) ?? 0));
            seg.done = hubDone;
            seg.todo = Math.max(0, hubTot - hubDone);
            total = seg.done + seg.active + seg.verify + seg.blocked + seg.todo;
          }

          const isEmpty = total === 0;
          const pct = isEmpty ? null : Math.max(0, Math.min(100, Math.round((seg.done / total) * 100)));
          const segMeta = [
            { key: 'done', label: '끝남', count: seg.done },
            { key: 'active', label: '하는 중', count: seg.active },
            { key: 'verify', label: '검증 기다림', count: seg.verify },
            { key: 'blocked', label: '막힘', count: seg.blocked },
            { key: 'todo', label: '남음', count: seg.todo },
          ].map(s => ({
            ...s,
            pct: isEmpty ? 0 : (s.count / total) * 100,
          }));
          const health = HOME_HEALTH_LABEL[e.meta.health] ? e.meta.health : 'on_track';
          const dueLabel = e.meta.hasDue ? hmFormatDueDate(e.meta.dueMs, nowMs) : '마감 없음';
          let dDayLabel = '';
          if (e.meta.hasDue && health !== 'done' && e.meta.dueBadge && e.meta.dueBadge !== dueLabel) {
            dDayLabel = e.meta.dueBadge;
          }
          let timeline = null;
          if (e.meta.hasStart && e.meta.hasDue && e.meta.dueMs > e.meta.startMs) {
            const startDay = hmLocalDayIndex(e.meta.startMs);
            const dueDay = hmLocalDayIndex(e.meta.dueMs);
            const nowDay = hmLocalDayIndex(nowMs);
            if (startDay !== null && dueDay !== null && nowDay !== null) {
              const span = Math.max(1, dueDay - startDay);
              const rawPct = ((nowDay - startDay) / span) * 100;
              timeline = {
                startMs: e.meta.startMs,
                dueMs: e.meta.dueMs,
                startLabel: hmFormatDueDate(e.meta.startMs, nowMs),
                dueLabel: hmFormatDueDate(e.meta.dueMs, nowMs),
                todayPct: Math.max(0, Math.min(100, rawPct)),
                todayInRange: rawPct >= 0 && rawPct <= 100,
              };
            }
          }
          const dueChange = hmMilestoneDueChange(m);
          const summaryAria = isEmpty
            ? `${label}: 할일 없음`
            : `${label}: ${segMeta.map(s => `${s.label} ${s.count}`).join(', ')} (총 ${total}개)`;
          return {
            milestoneId: mid || null,
            projectId: pid || null,
            projectName: projName,
            title,
            label,
            health,
            healthLabel: HOME_HEALTH_LABEL[health],
            startMs: e.meta.startMs,
            dueMs: e.meta.dueMs,
            dueLabel,
            dueExactTitle: e.meta.hasDue ? hmFormatExactDateTime(e.meta.dueMs) : '',
            daysLeft: e.meta.daysLeft,
            daysOverdue: e.meta.daysOverdue,
            dDayLabel,
            dueChangeCount: dueChange.count,
            dueChangeLabel: dueChange.label,
            timeline,
            total,
            done: seg.done,
            pct,
            isEmpty,
            segments: seg,
            segmentList: segMeta,
            summaryAria,
          };
        })
        .sort((a, b) => {
          const ha = HOME_HEALTH_ORDER[a.health] ?? 3;
          const hb = HOME_HEALTH_ORDER[b.health] ?? 3;
          if (ha !== hb) return ha - hb;
          const aHas = a.dueMs !== null;
          const bHas = b.dueMs !== null;
          if (aHas !== bHas) return aHas ? -1 : 1;
          if (aHas && bHas && a.dueMs !== b.dueMs) return a.dueMs - b.dueMs;
          return a.label.localeCompare(b.label);
        })
      : null;

    // 4b. Overlaps: 2+ active (running/dispatched/accepted) tasks sharing same area_id with different assignees
    const possibleOverlaps = [];
    if (countableTasks) {
      const byArea = new Map();
      countableTasks.forEach(t => {
        const st = String(t.status || '').trim().toLowerCase();
        if (!HOME_OVERLAP_STATUSES.has(st)) return;
        const areaId = String(t.area_id || '').trim();
        const who = resolveTaskAssigneeInfo(t);
        if (!areaId || !who) return;
        if (!byArea.has(areaId)) byArea.set(areaId, { areaName: resolveTaskAreaName(t), list: [] });
        byArea.get(areaId).list.push({ t, who });
      });
      byArea.forEach((bucket, areaId) => {
        const uniqByKey = new Map();
        bucket.list.forEach(({ who }) => {
          if (!uniqByKey.has(who.key)) uniqByKey.set(who.key, who);
        });
        if (uniqByKey.size >= 2) {
          const uniqueWho = Array.from(uniqByKey.values());
          const assigneeLabels = uniqueWho.map(w => w.label);
          possibleOverlaps.push({
            areaId,
            areaName: bucket.areaName,
            assignees: uniqueWho.map(w => w.id),
            assigneeLabels,
            taskIds: bucket.list.map(({ t }) => String(t.task_id || '')).filter(Boolean),
            summary: `${hmJoinWithWaGwa(assigneeLabels)}, ${bucket.areaName}`,
          });
        }
      });
      possibleOverlaps.sort((a, b) => a.areaName.localeCompare(b.areaName));
    }

    // 4c. Participants (1 row per participant, hides raw device IDs, human assignees never show "신호 없음")
    const threadByTaskId = new Map();
    if (Array.isArray(opts.threads)) {
      opts.threads.forEach(th => {
        if (!th || typeof th !== 'object') return;
        const tid = String(th.task_id || '').trim();
        if (!tid) return;
        const prev = threadByTaskId.get(tid);
        const prevAt = prev ? (hmFiniteNonNeg(prev.updated_at ?? prev.created_at) ?? 0) : -1;
        const curAt = hmFiniteNonNeg(th.updated_at ?? th.created_at) ?? 0;
        if (!prev || curAt >= prevAt) threadByTaskId.set(tid, th);
      });
    }

    const extractLatestNoteFromTask = t => {
      if (!t || typeof t !== 'object') return { text: '', at: null };
      const pickEntry = raw => {
        if (!raw) return { text: '', at: null };
        if (typeof raw === 'string') return { text: raw.replace(/\s+/g, ' ').trim(), at: null };
        if (typeof raw === 'object') {
          const text = String(raw.body ?? raw.text ?? raw.content ?? raw.message ?? raw.note ?? raw.summary ?? raw.title ?? '').replace(/\s+/g, ' ').trim();
          const at = hmFiniteNonNeg(raw.at ?? raw.updated_at ?? raw.created_at ?? raw.ts);
          return { text, at: at !== null && at > 0 ? at : null };
        }
        return { text: '', at: null };
      };
      const directFields = [
        t.latest_worklog, t.last_worklog, t.latest_note, t.last_note,
        t.progress_note, t.latest_comment, t.last_comment, t.last_message,
        t.status_note, t.checkpoint_note,
      ];
      for (const f of directFields) {
        const parsed = pickEntry(f);
        if (parsed.text) return { text: parsed.text, at: parsed.at || hmFiniteNonNeg(t.updated_at ?? t.last_heartbeat) || null };
      }
      const listFields = [t.worklogs, t.comments, t.recent_comments];
      for (const arr of listFields) {
        if (!Array.isArray(arr) || !arr.length) continue;
        for (let i = arr.length - 1; i >= 0; i--) {
          const parsed = pickEntry(arr[i]);
          if (parsed.text) return { text: parsed.text, at: parsed.at || hmFiniteNonNeg(t.updated_at) || null };
        }
      }
      const tid = String(t.task_id || '').trim();
      const linkedThread = tid ? threadByTaskId.get(tid) : null;
      if (linkedThread) {
        const tParsed = pickEntry(
          linkedThread.last_comment_body || linkedThread.latest_comment || linkedThread.last_message || linkedThread.summary
        );
        if (tParsed.text) {
          return { text: tParsed.text, at: tParsed.at || hmFiniteNonNeg(linkedThread.updated_at ?? linkedThread.created_at) || null };
        }
      }
      const reason = String(t.blocked_reason || t.no_progress_reason || t.stuck_reason || '').replace(/\s+/g, ' ').trim();
      if (reason) return { text: reason, at: hmFiniteNonNeg(t.updated_at ?? t.last_heartbeat) || null };
      return { text: '', at: null };
    };

    const pickBestWork = taskList => {
      if (!taskList || !taskList.length) {
        return { text: '대기 중', topTitle: '', count: 0, taskId: null, taskIds: [], topStatus: '', lastNote: '아직 남긴 말이 없어요', hasLastNote: false, lastNoteAt: null, lastNoteElapsed: '', lastNoteExactTitle: '' };
      }
      const activePool = taskList.filter(t => !hmTaskDone(t.status));
      if (!activePool.length) {
        return { text: '대기 중', topTitle: '', count: 0, taskId: null, taskIds: [], topStatus: '', lastNote: '아직 남긴 말이 없어요', hasLastNote: false, lastNoteAt: null, lastNoteElapsed: '', lastNoteExactTitle: '' };
      }
      activePool.sort((a, b) => {
        const ra = HOME_WORK_STATUS_RANK[String(a.status || '').trim().toLowerCase()] ?? 9;
        const rb = HOME_WORK_STATUS_RANK[String(b.status || '').trim().toLowerCase()] ?? 9;
        if (ra !== rb) return ra - rb;
        return (hmFiniteNonNeg(b.updated_at) ?? 0) - (hmFiniteNonNeg(a.updated_at) ?? 0);
      });
      const top = activePool[0];
      const title = hmCleanTitle(top.title, top.task_id || '할일');
      const noteInfo = extractLatestNoteFromTask(top);
      const hasLastNote = Boolean(noteInfo.text);
      const lastNoteAt = noteInfo.at || null;
      return {
        text: activePool.length > 1 ? `${title} 그 밖에 ${activePool.length - 1}개` : title,
        topTitle: title,
        count: activePool.length,
        taskId: String(top.task_id || '') || null,
        taskIds: activePool.map(t => String(t.task_id || '')).filter(Boolean),
        topStatus: String(top.status || '').trim().toLowerCase(),
        lastNote: hasLastNote ? noteInfo.text : '아직 남긴 말이 없어요',
        hasLastNote,
        lastNoteAt,
        lastNoteElapsed: lastNoteAt ? hmFormatElapsedKo(Math.max(0, nowMs - lastNoteAt), 'ms') : '',
        lastNoteExactTitle: lastNoteAt ? hmFormatExactDateTime(lastNoteAt) : '',
      };
    };

    const participants = [];
    const seenAgentKeys = new Set();
    const seenHumanKeys = new Set();
    const peopleByName = new Map();
    const mergedTasksByHumanKey = new Map();

    rawPeople.forEach(p => {
      if (!p || typeof p !== 'object') return;
      if (String(p.status || '').trim().toLowerCase() === 'removed') return;
      const pid = String(p.person_id || p.id || '').trim();
      const dispName = String(p.display_name || p.name || (pid === 'owner' ? '대표' : pid)).trim();
      if (dispName) peopleByName.set(dispName.toLowerCase(), pid || dispName);
    });

    const addMergedHumanTask = (humanKey, task) => {
      if (!humanKey || !task) return;
      if (!mergedTasksByHumanKey.has(humanKey)) mergedTasksByHumanKey.set(humanKey, new Map());
      const tid = String(task.task_id || `${mergedTasksByHumanKey.get(humanKey).size}`);
      mergedTasksByHumanKey.get(humanKey).set(tid, task);
    };

    const formatDeviceLabel = d => {
      const disp = String((d && d.display_name) || '').trim();
      const hostId = String((d && d.host_id) || '').trim();
      const personName = String((d && d.person_name) || '').trim();
      const cleanComp = (!hmLooksLikeRawHostId(disp, hostId)) ? disp : '연결된 컴퓨터';
      if (personName && cleanComp && !cleanComp.includes(personName)) {
        return `${cleanComp} (${personName})`;
      }
      return cleanComp;
    };

    if (liveDevices) {
      liveDevices.forEach(d => {
        const pres = hmDevicePresence(d, nowMs);
        const hostId = String(d.host_id || '').trim();
        const devPersonId = String(d.person_id || '').trim();
        const devPersonName = String(d.person_name || '').trim();
        const compLabel = formatDeviceLabel(d);
        const sigLabel = hmFormatSignalAge(d, nowMs, pres);
        const members = Array.isArray(d.members) ? d.members : [];
        members.forEach(m => {
          if (!m) return;
          const peerId = String(m.peer_id || m.agent_id || m.name || '').trim();
          const dispName = String(m.display_name || m.name || peerId || '에이전트').trim();
          const dispLow = dispName.toLowerCase();
          const mPersonId = String(m.person_id || '').trim();
          const key = peerId || dispName;
          if (!key || seenAgentKeys.has(key)) return;

          const mTasks = countableTasks
            ? countableTasks.filter(t => {
              if (hmTaskIsHuman(t, humanIds)) return false;
              const aid = String(t.assignee_id || '').trim();
              return aid && (aid === peerId || (m.agent_id && aid === String(m.agent_id)));
            })
            : [];

          // Deduplicate: if this member IS the same person (e.g. 민지), merge into the person row instead of adding twice!
          const matchedHumanKey = (mPersonId && peopleMap.has(mPersonId) && (m.is_human || m.kind === 'human' || dispLow === String(peopleMap.get(mPersonId).display_name || peopleMap.get(mPersonId).name || '').trim().toLowerCase() || peerId === mPersonId))
            ? mPersonId
            : (peopleMap.has(peerId)
              ? peerId
              : (peopleByName.has(dispLow) ? peopleByName.get(dispLow) : ''));
          if (matchedHumanKey) {
            seenAgentKeys.add(key);
            mTasks.forEach(t => addMergedHumanTask(matchedHumanKey, t));
            return;
          }
          // Also handle device with person_name matching member display_name even without people list
          if (devPersonId && devPersonName && dispLow === devPersonName.toLowerCase()) {
            seenAgentKeys.add(key);
            mTasks.forEach(t => addMergedHumanTask(devPersonId, t));
            return;
          }

          seenAgentKeys.add(key);
          const annotatedTasks = mTasks.map(t => ({ ...t, _stuck: effectiveTaskStuck(t) }));
          const work = pickBestWork(mTasks);
          const st = deriveParticipantStatus({ kind: 'agent', presence: pres }, annotatedTasks);
          const devLastSeenMs = hmFiniteNonNeg(d && d.last_seen_at);
          const showComputer = Boolean(compLabel && compLabel.trim().toLowerCase() !== dispName.trim().toLowerCase());

          participants.push({
            key: `agent:${key}`,
            refId: peerId || key,
            hostId: hostId || '',
            kind: 'agent',
            name: dispName,
            computer: compLabel,
            showComputer,
            currentWork: work.text,
            currentTaskTitle: work.topTitle,
            currentTaskId: work.taskId,
            assignedTaskIds: work.taskIds,
            activeCount: work.count,
            lastNote: work.lastNote,
            hasLastNote: work.hasLastNote,
            lastNoteAt: work.lastNoteAt,
            lastNoteElapsed: work.lastNoteElapsed,
            lastNoteExactTitle: work.lastNoteExactTitle,
            statusLabel: st.statusLabel,
            statusTone: st.statusTone,
            lastSignal: sigLabel,
            lastSignalTitle: devLastSeenMs ? hmFormatExactDateTime(devLastSeenMs) : '',
            presence: pres,
          });
        });
      });
    }

    // Collect humans from `people` and from any human-assigned tasks
    const pushHumanParticipant = (personId, displayName, invitedByText) => {
      const pid = String(personId || '').trim();
      const name = String(displayName || (pid === 'owner' ? '대표' : pid)).trim();
      const key = pid || name;
      const nameLow = name.toLowerCase();
      if (!key || seenHumanKeys.has(key) || seenHumanKeys.has(`name:${nameLow}`)) return;
      seenHumanKeys.add(key);
      if (nameLow) seenHumanKeys.add(`name:${nameLow}`);

      const hTaskMap = new Map();
      if (countableTasks) {
        countableTasks.forEach(t => {
          if (!hmTaskIsHuman(t, humanIds)) return;
          const tPid = String(t.assignee_person_id || t.assignee_id || '').trim();
          const tName = String(t.assignee_name || '').trim();
          if ((pid && tPid === pid) || (name && tName === name)) {
            const tid = String(t.task_id || `${hTaskMap.size}`);
            hTaskMap.set(tid, t);
          }
        });
      }
      if (mergedTasksByHumanKey.has(key)) {
        mergedTasksByHumanKey.get(key).forEach((t, tid) => hTaskMap.set(tid, t));
      }
      const hTasks = Array.from(hTaskMap.values());
      const work = pickBestWork(hTasks);
      const st = deriveParticipantStatus({ kind: 'human', presence: 'human' }, hTasks);
      const hCompLabel = invitedByText || (pid === 'owner' ? '직접 참여' : '초대된 팀원');
      const showComputer = Boolean(hCompLabel && hCompLabel.trim().toLowerCase() !== name.trim().toLowerCase());
      const hSig = work.lastNoteElapsed ? (work.lastNoteElapsed === '방금' ? '방금' : `${work.lastNoteElapsed} 전`) : '사람 담당';

      participants.push({
        key: `human:${key}`,
        refId: pid || key,
        hostId: '',
        kind: 'human',
        name,
        computer: hCompLabel,
        showComputer,
        currentWork: work.text,
        currentTaskTitle: work.topTitle,
        currentTaskId: work.taskId,
        assignedTaskIds: work.taskIds,
        activeCount: work.count,
        lastNote: work.lastNote,
        hasLastNote: work.hasLastNote,
        lastNoteAt: work.lastNoteAt,
        lastNoteElapsed: work.lastNoteElapsed,
        lastNoteExactTitle: work.lastNoteExactTitle,
        statusLabel: st.statusLabel,
        statusTone: st.statusTone,
        lastSignal: hSig,
        lastSignalTitle: work.lastNoteExactTitle || '',
        presence: 'human',
      });
    };

    rawPeople.forEach(p => {
      if (!p || typeof p !== 'object') return;
      if (String(p.status || '').trim().toLowerCase() === 'removed') return;
      const pid = String(p.person_id || p.id || '').trim();
      const dispName = String(p.display_name || p.name || (pid === 'owner' ? '대표' : pid)).trim();
      const invBy = String(p.invited_by_name || p.invited_by || '').trim();
      let sourceLabel = '';
      if (invBy) {
        const invPerson = peopleMap.get(invBy);
        const invName = (invPerson && (invPerson.display_name || invPerson.name)) || (invBy === 'owner' ? '대표' : invBy);
        sourceLabel = `${invName} 초대`;
      } else if (Array.isArray(p.devices) && p.devices.length > 0) {
        const firstDev = p.devices.find(x => x && !hmLooksLikeRawHostId(x.display_name, x.host_id));
        if (firstDev) sourceLabel = String(firstDev.display_name).trim();
      }
      pushHumanParticipant(pid, dispName, sourceLabel);
    });

    if (countableTasks) {
      countableTasks.forEach(t => {
        if (!hmTaskIsHuman(t, humanIds)) return;
        const pid = String(t.assignee_person_id || t.assignee_id || '').trim();
        const dispName = String(t.assignee_name || (pid === 'owner' ? '대표' : pid)).trim();
        const invBy = String(t.invited_by_name || t.invited_by || '').trim();
        pushHumanParticipant(pid, dispName, invBy ? `${invBy} 초대` : '');
      });
    }

    // Sort participant table: "신호 없음" (0) and "막힘" (1) at the very top
    participants.sort((a, b) => {
      const sa = HOME_PARTICIPANT_STATUS_ORDER[a.statusLabel] ?? 8;
      const sb = HOME_PARTICIPANT_STATUS_ORDER[b.statusLabel] ?? 8;
      if (sa !== sb) return sa - sb;
      if (a.kind !== b.kind) return a.kind === 'agent' ? -1 : 1;
      return a.name.localeCompare(b.name);
    });

    // Derive top KPI working summary DIRECTLY from the deduplicated participants list
    // Invariant: sum(workingCounts) === participants.length
    const workingCounts = { '신호 없음': 0, '막힘': 0, '검증 기다림': 0, '일하는 중': 0, '쉬는 중': 0 };
    if (participants.length > 0) {
      participants.forEach(p => {
        if (Object.prototype.hasOwnProperty.call(workingCounts, p.statusLabel)) {
          workingCounts[p.statusLabel] += 1;
        } else {
          workingCounts['쉬는 중'] += 1;
        }
      });
      workingActive = workingCounts['일하는 중'];
      workingTotal = participants.length;
      if (liveWorking === null) liveWorking = workingActive;
      const restParts = [];
      ['신호 없음', '막힘', '검증 기다림', '쉬는 중'].forEach(label => {
        if (workingCounts[label] > 0) restParts.push(`${label} ${workingCounts[label]}`);
      });
      workingSub = (workingTotal - workingActive === 0) ? '모두 일하는 중' : restParts.join(' · ');
    }

    // 4d. Ready unassigned tasks: queued/requeued, no assignee, all deps done, start_at passed (or unset)
    const allDoneTaskIds = new Set(
      (rawTasks || [])
        .filter(t => t && hmTaskDone(t.status))
        .map(t => String(t.task_id || '').trim())
        .filter(Boolean)
    );
    const unassignedReadyList = countableTasks
      ? countableTasks
        .filter(t => {
          const st = String(t.status || '').trim().toLowerCase();
          if (st !== 'queued' && st !== 'requeued') return false;
          if (String(t.assignee_id || '').trim()) return false;
          if (String(t.assignee_person_id || '').trim()) return false;
          const startAt = hmFiniteNonNeg(t.start_at);
          if (startAt !== null && startAt > nowMs) return false;
          const deps = Array.isArray(t.depends_on)
            ? t.depends_on
            : (Array.isArray(t.blocked_by) ? t.blocked_by : []);
          if (deps.some(d => {
            const depId = (d && typeof d === 'object') ? String(d.task_id || '').trim() : String(d || '').trim();
            return depId && !allDoneTaskIds.has(depId);
          })) return false;
          return true;
        })
        .map(t => ({
          taskId: String(t.task_id || '').trim(),
          projectId: String(t.project_id || scopePid || '').trim() || null,
          areaName: resolveTaskAreaName(t),
          title: hmCleanTitle(t.title, t.task_id || '할일'),
          priority: String(t.priority || '').trim() || null,
          startAt: hmFiniteNonNeg(t.start_at),
        }))
      : null;
    const unassignedReadyCount = unassignedReadyList ? unassignedReadyList.length : null;

    // ---------------------------------------------------------
    // 5. 확인할 일 queue (exact priority order 1..6, top 5)
    // ---------------------------------------------------------
    const queue = [];
    const seenKeys = new Set();
    const linkedBlockedThreadIds = new Set();
    const linkUnconfirmedTaskIds = new Set();
    const sevRank = s => {
      const k = String(s || '').toLowerCase();
      if (k === 'critical' || k === 'danger') return 0;
      if (k === 'warn' || k === 'high') return 1;
      return 2;
    };
    const pushItem = entry => {
      if (!entry || !entry.key || seenKeys.has(entry.key)) return;
      seenKeys.add(entry.key);
      if (entry.keepTab === undefined) entry.keepTab = true;
      if (entry.waitingOnOthers === undefined) {
        entry.waitingOnOthers = entry.category === 'waiting_verify';
      }
      const snoozedExp = inboxSnoozedMap[entry.key];
      entry.snoozedUntil = (Number.isFinite(snoozedExp) && snoozedExp > nowMs) ? snoozedExp : null;
      entry.snoozed = Boolean(entry.snoozedUntil);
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
      if (!hmIsRawMetaSubtitle(rawSub)) return hmReasonSentence(String(rawSub || '').replace(/\bdecision\b/gi, '결정'), fallback);
      const waitTxt = hmFormatWaitAge(createdAt, nowMs);
      return waitTxt || fallback;
    };

    // v0.2.8 item 2: 막힌 까닭을 먼저 표시 ("이전할 서버 비밀번호가 없음 · 할일 2개가 기다려요")
    const hmBlockedReasonText = (primaryObj, linkedTask, wCnt, createdAt, rawSubtitle) => {
      const meta = (primaryObj && primaryObj.meta && typeof primaryObj.meta === 'object') ? primaryObj.meta : {};
      const tMeta = (linkedTask && linkedTask.meta && typeof linkedTask.meta === 'object') ? linkedTask.meta : {};
      const candidates = [
        primaryObj && primaryObj.block_reason,
        meta.block_reason,
        linkedTask && linkedTask.block_reason,
        linkedTask && linkedTask.blocked_reason,
        linkedTask && linkedTask.close_reason,
        tMeta.block_reason,
      ];
      let reason = '';
      for (const c of candidates) {
        const txt = String(c || '').replace(/\s+/g, ' ').trim();
        if (txt && !hmIsRawMetaSubtitle(txt)) {
          reason = txt.replace(/[.]+$/, '');
          break;
        }
      }
      if (!reason && rawSubtitle && !hmIsRawMetaSubtitle(rawSubtitle)) {
        reason = String(rawSubtitle).replace(/\s+/g, ' ').trim().replace(/[.]+$/, '');
      }
      const waitSuffix = wCnt > 0 ? `할일 ${wCnt}개가 기다려요` : '';
      if (reason && waitSuffix) return `${reason} · ${waitSuffix}`;
      if (reason) return hmReasonSentence(reason, reason);
      if (waitSuffix) return waitSuffix;
      const waitTxt = hmFormatWaitAge(createdAt, nowMs);
      return waitTxt || '진행이 막혀 있어 이유를 확인하고 풀어 줘야 해요.';
    };

    // v0.2.8 item 3: 같은 할일의 막힘 안건([blocked] …)은 그 할일 한 줄로 합치기
    const blockedTaskIds = new Set();
    const blockedTaskCleanTitles = new Set();
    const registerBlockedTask = (tid, title) => {
      const id = String(tid || '').trim();
      if (id) blockedTaskIds.add(id);
      const cl = hmCleanTitle(title, '').toLowerCase().trim();
      if (cl && cl.length >= 2) blockedTaskCleanTitles.add(cl);
    };
    if (countableTasks) {
      countableTasks.forEach(t => {
        if (t && String(t.status || '').trim().toLowerCase() === 'blocked') {
          registerBlockedTask(t.task_id, t.title);
        }
      });
    }
    if (scopedInbox) {
      scopedInbox.forEach(it => {
        if (!it || String(it.kind || '').trim().toLowerCase() !== 'blocked_task') return;
        const meta = (it.meta && typeof it.meta === 'object') ? it.meta : {};
        registerBlockedTask(it.task_id || meta.task_id || it.ref_id, meta.task_title || it.title);
        if (it.thread_id) linkedBlockedThreadIds.add(String(it.thread_id));
        if (meta.thread_id) linkedBlockedThreadIds.add(String(meta.thread_id));
        if (Array.isArray(it.linked_thread_ids)) it.linked_thread_ids.forEach(x => linkedBlockedThreadIds.add(String(x)));
      });
    }
    const threadById = new Map();
    rawThreads.forEach(th => {
      if (!th || !th.thread_id) return;
      const thrId = String(th.thread_id).trim();
      threadById.set(thrId, th);
      const thTaskId = String(th.task_id || '').trim();
      const thKind = String(th.kind || '').trim().toLowerCase();
      const isBlockedThread = thKind === 'blocker' || /^\[blocked\]/i.test(String(th.title || '').trim());
      if (isBlockedThread && thTaskId && blockedTaskIds.has(thTaskId)) {
        linkedBlockedThreadIds.add(thrId);
      }
    });
    const isDuplicateBlockedThread = (thrId, title, taskId) => {
      const id = String(thrId || '').trim();
      if (id && linkedBlockedThreadIds.has(id)) return true;
      const tid = String(taskId || '').trim();
      if (tid && blockedTaskIds.has(tid)) return true;
      const rawTitle = String(title || '').trim();
      const hasBlockedPrefix = /^\[blocked\]\s*/i.test(rawTitle);
      if (!hasBlockedPrefix) return false;
      const stripped = hmCleanTitle(rawTitle.replace(/^\[blocked\]\s*/i, ''), '').toLowerCase().trim();
      if (stripped && blockedTaskCleanTitles.has(stripped)) return true;
      const thObj = id ? threadById.get(id) : null;
      if (thObj && thObj.task_id && blockedTaskIds.has(String(thObj.task_id).trim())) return true;
      return false;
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
        const areas = Array.from(new Set([
          it.area_name || meta.area_label || (aid && areaMap.get(aid)) || (linkedTask && resolveTaskAreaName(linkedTask)) || '',
          ...(Array.isArray(meta.affected_areas) ? meta.affected_areas : []),
        ].map(x => String(x || '').trim()).filter(Boolean)));
        const waitAgeLabel = hmFormatWaitAge(createdAt, nowMs);

        if (kind === 'blocked_task') {
          if (thrId) linkedBlockedThreadIds.add(thrId);
          if (Array.isArray(it.linked_thread_ids)) it.linked_thread_ids.forEach(x => linkedBlockedThreadIds.add(String(x)));
          const wCnt = waitingCountFor(tid, it.waiting_count ?? meta.waiting_count);
          const reason = hmBlockedReasonText(it, linkedTask, wCnt, createdAt, it.subtitle);
          const blkRawTitle = hmCleanTitle(meta.task_title || it.title, tid || '막힌 할일');
          pushItem({
            key: tid ? `task:${tid}` : `inbox:${it.id}`,
            category: 'blocked',
            priority: 1,
            severityRank: sevRank(it.severity || 'danger'),
            waitingCount: wCnt,
            createdAt,
            waitAgeLabel,
            areas,
            kindLabel: '막힘',
            tone: 'danger',
            rawTitle: blkRawTitle,
            title: hmFormatQuestionTitle('blocked_task', blkRawTitle),
            reason,
            targetType: 'task',
            targetId: tid || String(it.ref_id || ''),
            projectId: projId || null,
            actions: [
              { action: 'unblock', label: '풀어 주기', primary: true, targetType: 'task', targetId: tid || String(it.ref_id || ''), inboxKind: kind },
            ],
          });
        } else if (kind === 'link_unconfirmed') {
          const taskId = tid || String(it.ref_id || '').trim();
          if (taskId) linkUnconfirmedTaskIds.add(taskId);
          const evidenceId = String(meta.evidence_id || it.evidence_id || '').trim();
          const taskTitle = hmCleanTitle(meta.task_title || (linkedTask && linkedTask.title) || '', taskId || '할일');
          const reporterHostId = String(meta.reporter_host_id || '').trim();
          const targetHead = String(meta.target_head || '').trim();
          const shortHead = targetHead ? targetHead.slice(0, 7) : '';
          const forkId = String(meta.fork_id || '').trim();
          const areaLabel = String(meta.area_label || it.area_name || '').trim();
          const reasonParts = [taskTitle];
          if (reporterHostId) reasonParts.push(`보낸 컴퓨터: ${reporterHostId}`);
          if (shortHead) reasonParts.push(`커밋: ${shortHead}`);
          if (forkId) reasonParts.push(`fork_id: ${forkId}`);
          const reason = reasonParts.filter(Boolean).join(' · ')
            || humanRowReason(it.subtitle, createdAt, '통과가 왔는데 이 할일의 것인지 확실하지 않아요.');
          pushItem({
            key: `link_unconfirmed:${evidenceId || it.id || taskId}`,
            category: 'link_unconfirmed',
            priority: 2,
            severityRank: sevRank(it.severity || 'warn'),
            waitingCount: 0,
            createdAt,
            waitAgeLabel,
            areas,
            kindLabel: '연결 확인',
            tone: 'warn',
            title: hmCleanTitle(it.title, '통과가 왔는데 이 할일의 것인지 확실하지 않아요'),
            reason,
            targetType: 'task',
            targetId: taskId,
            projectId: projId || null,
            linkMeta: {
              taskId,
              taskTitle,
              evidenceId,
              reporterHostId,
              targetHead,
              shortHead,
              forkId,
              areaLabel,
            },
            actions: [
              {
                action: 'confirm_link',
                label: '이 할일의 통과가 맞아요',
                primary: true,
                targetType: 'task',
                targetId: taskId,
                evidenceId,
                inboxKind: kind,
              },
              {
                action: 'dismiss_link',
                label: '아니에요',
                primary: false,
                targetType: 'task',
                targetId: taskId,
                evidenceId,
                inboxKind: kind,
              },
            ],
          });
        } else if (kind === 'link_conflict') {
          const taskId = tid || String(it.ref_id || '').trim();
          const forkId = String(meta.fork_id || '').trim();
          const rawConflictIds = Array.isArray(meta.conflicting_task_ids) ? meta.conflicting_task_ids : [];
          const conflictingTaskIds = Array.from(new Set(rawConflictIds.map(x => String(x || '').trim()).filter(Boolean)));
          const reasonParts = [];
          if (forkId) reasonParts.push(`fork_id: ${forkId}`);
          if (conflictingTaskIds.length) reasonParts.push(`충돌 할일: ${conflictingTaskIds.join(', ')}`);
          const reason = reasonParts.join(' · ')
            || humanRowReason(it.subtitle, createdAt, '같은 fork_id가 적힌 할일들을 확인해 주세요.');
          pushItem({
            key: `link_conflict:${forkId || it.id}:${taskId}`,
            category: 'link_conflict',
            priority: 2,
            severityRank: sevRank(it.severity || 'warn'),
            waitingCount: 0,
            createdAt,
            waitAgeLabel,
            areas,
            kindLabel: 'fork_id 충돌',
            tone: 'warn',
            title: hmCleanTitle(it.title, '같은 fork_id가 여러 할일에 적혀 있어요'),
            reason,
            targetType: 'task',
            targetId: taskId,
            projectId: projId || null,
            conflictMeta: {
              taskId,
              forkId,
              conflictingTaskIds,
            },
            actions: [],
          });
        } else if (kind === 'member_check' || kind === 'merge_pr' || kind === 'unattributed_check') {
          const isMemberCheck = kind === 'member_check';
          const rawSub = String(it.subtitle || '');
          const isMeDone = isMemberCheck && (
            meta.me_done === true
            || /다\s*했대요/.test(rawSub)
          );
          const memberDoneName = String(meta.member_name || '').trim();
          const parsedMcName = memberDoneName || (() => {
            const m = rawSub.match(/([^\s·|]+)님이\s*다\s*했대요/);
            return (m && m[1]) ? m[1] : '팀원';
          })();
          const memberDoneLabel = isMeDone ? `${parsedMcName}님이 다 했대요` : '';
          const hasPr = hmHasPositivePrNumber(it.pr_number)
            || hmHasPositivePrNumber(meta.pr_number)
            || Boolean(linkedTask && hmHasPositivePrNumber(linkedTask.pr_number));
          const isVerified = Boolean(linkedTask && String(linkedTask.status || '').trim().toLowerCase() === 'verified');
          const canOneClickClose = !isMemberCheck && !hasPr && isVerified;
          const inspectTarget = hasPr ? 'inflight' : 'task';
          const mcRawTitle = hmCleanTitle(meta.task_title || it.title, tid || '확인 대기 할일');
          const mcDisplayTitle = isMeDone
            ? hmFormatQuestionTitle('member_check_me_done', mcRawTitle, { memberName: parsedMcName })
            : mcRawTitle;
          const mcReason = isMeDone
            ? (mcRawTitle ? `${mcRawTitle} · ${memberDoneLabel}` : memberDoneLabel)
            : humanRowReason(
              it.subtitle,
              createdAt,
              hasPr ? 'PR 병합 전 내용을 확인해 주세요.' : '결과를 확인한 뒤 마감해 주세요.'
            );
          const memberActions = isMeDone
            ? [
              { action: 'approve_member_done', label: '확인했어요', primary: true, targetType: 'task', targetId: tid || String(it.ref_id || ''), inboxKind: kind },
              { action: 'return_member_done', label: '돌려보내기', primary: false, targetType: 'task', targetId: tid || String(it.ref_id || ''), inboxKind: kind },
            ]
            : (canOneClickClose
              ? [
                { action: 'close', label: '마감하기', primary: true, targetType: 'task', targetId: tid || String(it.ref_id || ''), inboxKind: kind },
                { action: 'inspect', label: '확인하기', primary: false, targetType: inspectTarget, targetId: tid || String(it.ref_id || ''), inboxKind: kind },
              ]
              : [
                { action: 'inspect', label: '확인하기', primary: true, targetType: inspectTarget, targetId: tid || String(it.ref_id || ''), inboxKind: kind },
              ]);
          pushItem({
            key: tid ? `task:${tid}` : `inbox:${it.id}`,
            category: 'verifying',
            priority: 2,
            severityRank: sevRank(it.severity || 'warn'),
            waitingCount: 0,
            createdAt,
            waitAgeLabel,
            areas,
            kindLabel: '확인 대기',
            tone: 'warn',
            rawTitle: mcRawTitle,
            title: mcDisplayTitle,
            reason: mcReason,
            targetType: inspectTarget,
            targetId: tid || String(it.ref_id || ''),
            projectId: projId || null,
            actions: memberActions,
          });
        } else if (kind === 'thread') {
          const thrObj = thrId ? threadById.get(thrId) : null;
          if (isDuplicateBlockedThread(thrId, it.title, meta.task_id || (thrObj && thrObj.task_id))) return;
          const thrAreas = Array.from(new Set([
            ...areas,
            ...(thrObj && thrObj.area_name ? [String(thrObj.area_name).trim()] : []),
          ].filter(Boolean)));
          const thrWaitingRaw = String((thrObj && thrObj.waiting_on) || it.waiting_on || '').trim().toLowerCase();
          const isWaitingOnOthers = thrWaitingRaw === 'external' || thrWaitingRaw === 'agent';
          const thrOpts = hmParseThreadShortOptions(thrObj || it);
          const isIrrev = hmIsIrreversibleDecision(thrObj || it, thrOpts);
          pushItem({
            key: thrId ? `thread:${thrId}` : `inbox:${it.id}`,
            category: 'decision',
            priority: 4,
            severityRank: sevRank(it.severity || 'warn'),
            waitingCount: 0,
            createdAt,
            waitAgeLabel,
            areas: thrAreas,
            kindLabel: isWaitingOnOthers ? '다른 사람 기다림' : '결정 필요',
            tone: isWaitingOnOthers ? 'muted' : 'warn',
            title: hmCleanTitle(it.title, '결정 안건'),
            reason: humanRowReason(it.subtitle, createdAt, isWaitingOnOthers ? '다른 사람이나 에이전트 응답을 기다리고 있어요.' : '사람의 결정이 있어야 다음 단계로 가요.'),
            waitingOnOthers: isWaitingOnOthers,
            options: thrOpts,
            irreversible: isIrrev,
            targetType: 'thread',
            targetId: thrId || String(it.ref_id || ''),
            projectId: projId || null,
            actions: [
              { action: 'decide', label: '정하기', primary: !isWaitingOnOthers, targetType: 'thread', targetId: thrId || String(it.ref_id || ''), inboxKind: kind },
            ],
          });
        } else if (kind === 'area_approval' || kind === 'task_proposal') {
          const isArea = kind === 'area_approval';
          const targetType = isArea ? 'area' : 'task';
          const targetId = isArea ? (aid || String(it.ref_id || '')) : (tid || String(it.ref_id || ''));
          const areaObj = isArea ? rawAreas.find(a => a && a.area_id === targetId) : null;
          if (isArea && hmIsAreaRejected(targetId, rejectedAreasMap, areaObj)) return;
          const areaScopeFolders = (() => {
            if (!isArea) return [];
            const rawSub = String(it.subtitle || '');
            const scopeMatch = rawSub.match(/scope\s*:\s*([^·|]+?)(?:\s*[·|]|$)/i);
            const rawList = scopeMatch
              ? scopeMatch[1].split(',')
              : (Array.isArray(areaObj && areaObj.scope_globs) ? areaObj.scope_globs : []);
            return Array.from(new Set(rawList.map(g => String(g || '').trim().replace(/\/?\*\*.*$/, '').replace(/\/\*.*$/, '').replace(/\/+$/, '').trim()).filter(Boolean))).slice(0, 3);
          })();
          const areaPlainReason = areaScopeFolders.length
            ? `${areaScopeFolders.join(', ')} 폴더를 맡는 영역이에요. 승인하면 작업을 이어갈 수 있어요.`
            : '영역 경계를 승인해야 작업을 이어갈 수 있어요.';
          const proposerName = !isArea
            ? (String(meta.proposer_name || it.proposer_name || '').trim() || (() => {
              const subMatch = String(it.subtitle || '').match(/제안\s*:\s*([^·|]+)/);
              return (subMatch && subMatch[1]) ? subMatch[1].trim() : '';
            })() || null)
            : null;
          const apprRawTitle = hmCleanTitle(isArea ? (it.area_name || it.title) : (meta.task_title || it.title), targetId || '승인 요청');
          pushItem({
            key: `${targetType}:${targetId || it.id}`,
            category: 'approval',
            priority: 5,
            severityRank: sevRank(it.severity || 'info'),
            waitingCount: 0,
            createdAt,
            waitAgeLabel,
            areas,
            kindLabel: isArea ? '새 영역' : '제안',
            tone: 'info',
            rawTitle: apprRawTitle,
            title: isArea ? hmFormatQuestionTitle('area_approval', apprRawTitle) : apprRawTitle,
            reason: isArea
              ? (hmIsRawMetaSubtitle(it.subtitle) ? areaPlainReason : humanRowReason(it.subtitle, createdAt, areaPlainReason))
              : humanRowReason(it.subtitle, createdAt, '제안된 할일을 받으면 진행 목록에 올라가요.'),
            proposerName,
            targetType,
            targetId,
            projectId: projId || null,
            keepTab: true,
            actions: [
              { action: 'approve', label: isArea ? '승인하기' : '받기', primary: true, targetType, targetId, inboxKind: kind },
              { action: 'reject_proposal', label: '안 할래요', primary: false, targetType, targetId, inboxKind: kind },
            ],
          });
        } else if (kind === 'no_progress') {
          const mins = hmFiniteNonNeg(meta.no_progress_minutes ?? it.no_progress_minutes ?? (linkedTask && linkedTask.no_progress_minutes));
          const noProgElapsed = mins !== null ? hmFormatElapsedKo(Math.floor(mins), 'minutes') : '';
          const noProgText = noProgElapsed
            ? (noProgElapsed === '방금' ? '방금 소식 없음' : `${noProgElapsed}째 소식 없음`)
            : (linkedTask && hmTaskNoProgress(linkedTask) ? hmNoProgressReason(linkedTask) : '소식 없음');
          const rawTitle = String(meta.task_title || (linkedTask && linkedTask.title) || it.title || '').replace(/^\d+(?:분|시간|일)째\s*소식\s*없음\s*:\s*/, '').trim();
          const npCleanTitle = hmCleanTitle(rawTitle, tid || '소식 없는 할일');
          pushItem({
            key: tid ? `task:${tid}` : `inbox:${it.id}`,
            category: 'no_progress',
            priority: 3,
            severityRank: sevRank(it.severity || 'warn'),
            waitingCount: 0,
            createdAt,
            waitAgeLabel,
            areas,
            kindLabel: '소식 없음',
            tone: 'warn',
            rawTitle: npCleanTitle,
            title: hmFormatQuestionTitle('no_progress', npCleanTitle),
            reason: noProgText,
            targetType: 'task',
            targetId: tid || String(it.ref_id || ''),
            projectId: projId || null,
            actions: [
              { action: 'ask', label: '물어보기', primary: true, targetType: 'task', targetId: tid || String(it.ref_id || ''), inboxKind: kind },
              { action: 'reassign', label: '다시 맡기기', primary: false, targetType: 'task', targetId: tid || String(it.ref_id || ''), inboxKind: kind },
            ],
          });
        } else if (kind === 'stalled_assignment') {
          const fallbackMsg = '맡긴 할일이 시작되지 않았어요.';
          const titleMsg = String(it.title || '').trim();
          const reason = titleMsg
            ? hmReasonSentence(titleMsg, fallbackMsg)
            : humanRowReason(it.subtitle, createdAt, fallbackMsg);
          pushItem({
            key: tid ? `task:${tid}` : `inbox:${it.id}`,
            category: 'maybe_stuck',
            priority: 3,
            severityRank: sevRank(it.severity || 'warn'),
            waitingCount: 0,
            createdAt,
            waitAgeLabel,
            areas,
            kindLabel: '신호 없음',
            tone: 'warn',
            title: hmCleanTitle(meta.task_title || it.title, tid || '시작되지 않은 할일'),
            reason,
            targetType: 'task',
            targetId: tid || String(it.ref_id || ''),
            projectId: projId || null,
            actions: [
              { action: 'reassign', label: '다시 맡기기', primary: true, targetType: 'task', targetId: tid || String(it.ref_id || ''), inboxKind: kind },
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
            waitAgeLabel,
            areas,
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
          const reason = hmBlockedReasonText(t, t, wCnt, createdAt, '');
          const tAreas = t.area_name || t.area_id ? [resolveTaskAreaName(t)] : [];
          const blkRawTitle = hmCleanTitle(t.title, '막힌 할일');
          pushItem({
            key: `task:${tid}`,
            category: 'blocked',
            priority: 1,
            severityRank: 0,
            waitingCount: wCnt,
            createdAt,
            waitAgeLabel: hmFormatWaitAge(createdAt, nowMs),
            areas: tAreas,
            kindLabel: '막힘',
            tone: 'danger',
            rawTitle: blkRawTitle,
            title: hmFormatQuestionTitle('blocked_task', blkRawTitle),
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
            waitAgeLabel: hmFormatWaitAge(createdAt, nowMs),
            areas: t.area_name || t.area_id ? [resolveTaskAreaName(t)] : [],
            kindLabel: '확인 대기',
            tone: 'warn',
            title: hmCleanTitle(t.title, '확인 대기 할일'),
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
            waitAgeLabel: hmFormatWaitAge(createdAt, nowMs),
            areas: t.area_name || t.area_id ? [resolveTaskAreaName(t)] : [],
            kindLabel: '신호 없음',
            tone: 'warn',
            title: hmCleanTitle(t.title, '신호 없는 할일'),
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
            waitAgeLabel: hmFormatWaitAge(createdAt, nowMs),
            areas: t.area_name || t.area_id ? [resolveTaskAreaName(t)] : [],
            kindLabel: '제안',
            tone: 'info',
            title: hmCleanTitle(t.title, '승인 대기 할일'),
            reason: hmFormatWaitAge(createdAt, nowMs) || '제안된 할일을 받으면 진행 목록에 올라가요.',
            targetType: 'task',
            targetId: tid,
            projectId: projId,
            keepTab: true,
            actions: [
              { action: 'approve', label: '받기', primary: true, targetType: 'task', targetId: tid, inboxKind: 'task_proposal' },
              { action: 'reject_proposal', label: '안 할래요', primary: false, targetType: 'task', targetId: tid, inboxKind: 'task_proposal' },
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
            waitAgeLabel: hmFormatWaitAge(createdAt, nowMs),
            areas: t.area_name || t.area_id ? [resolveTaskAreaName(t)] : [],
            kindLabel: '검증 기다림',
            tone: 'muted',
            title: hmCleanTitle(t.title, '검증 기다림'),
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
      if (it.category === 'decision' && isDuplicateBlockedThread(it.targetId, it.title, null)) return false;
      if (it.category === 'waiting_verify' && it.targetId && linkUnconfirmedTaskIds.has(it.targetId)) return false;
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
    const actionableInboxItems = filteredQueue.filter(it => !it.waitingOnOthers && !it.snoozed);
    const waitingOnOthersItems = filteredQueue.filter(it => it.waitingOnOthers && !it.snoozed);
    const snoozedInboxItems = filteredQueue.filter(it => it.snoozed);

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
        lateMilestoneIds: lateEntries
          ? lateEntries.map(e => String((e.m && e.m.milestone_id) || '')).filter(Boolean)
          : [],
        atRiskMilestones,
        inboxCount,
        actionableInboxCount: actionableInboxItems.length,
        waitingOnOthersCount: waitingOnOthersItems.length,
        snoozedInboxCount: snoozedInboxItems.length,
        liveWorking,
        workingActive,
        workingTotal,
      },
      milestones: milestoneItems,
      participants,
      workingCounts,
      possibleOverlaps,
      unassignedReadyCount,
      unassignedReadyTasks: unassignedReadyList,
      flow: flowModel,
      inboxItems: filteredQueue,
      actionableInboxItems,
      waitingOnOthersItems,
      snoozedInboxItems,
      actionableInboxCount: actionableInboxItems.length,
      waitingOnOthersCount: waitingOnOthersItems.length,
      snoozedInboxCount: snoozedInboxItems.length,
      topInbox,
      inboxOverflowCount,
      hasData: Boolean(scopedTasks && scopedMilestones),
      inboxHasData: Boolean(scopedInbox || countableTasks || hubInboxRaw !== null),
    };
  }

  if (typeof globalThis !== 'undefined') {
    globalThis.buildHomeModel = buildHomeModel;
    globalThis.deriveParticipantStatus = deriveParticipantStatus;
    globalThis.hmDueCalendarMeta = hmDueCalendarMeta;
    globalThis.hmAssigneeLabel = hmAssigneeLabel;
    globalThis.hmGetRejectedAreasMap = hmGetRejectedAreasMap;
    globalThis.hmGetAreaRejection = hmGetAreaRejection;
    globalThis.hmIsAreaRejected = hmIsAreaRejected;
    globalThis.hmGetInboxSnoozedMap = hmGetInboxSnoozedMap;
    globalThis.hmIsInboxSnoozed = hmIsInboxSnoozed;
  }
