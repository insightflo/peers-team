(() => {
  "use strict";

  const POLL_INTERVAL_MS = 30000;
  const MAX_DEVICES_FALLBACK = 5;
  const CLOSED_PAGE_SIZE = 20;
  const BLOCK_DEDUPE_WINDOW_MS = 10000;
  const OWNER_CONFIRM_NOTICE = "대표가 확인하면 끝나요";

  const CLOSED_STATUSES = new Set(["done", "human_closed", "cancelled"]);
  const OWNER_REVIEW_STATUSES = new Set(["verifying", "verified"]);
  const PRE_START_STATUSES = new Set(["assigned", "dispatched", "queued", "requeued", "accepted"]);
  const AGENT_PRE_START_STATUSES = PRE_START_STATUSES;

  const STATUS_GROUPS = {
    running: { key: "running", label: "하는 중" },
    queued: { key: "waiting", label: "기다리는 중" },
    requeued: { key: "waiting", label: "기다리는 중" },
    dispatched: { key: "waiting", label: "기다리는 중" },
    accepted: { key: "waiting", label: "기다리는 중" },
    blocked: { key: "blocked", label: "막힘" },
    verifying: { key: "checking", label: "확인 기다림" },
    verified: { key: "checking", label: "확인 기다림" },
    done: { key: "closed", label: "완료" },
    human_closed: { key: "closed", label: "마감됨" },
    cancelled: { key: "closed", label: "취소됨" },
  };

  const STATUS_LABELS = {
    running: "하는 중",
    queued: "시작 전",
    requeued: "시작 전",
    assigned: "시작 전",
    dispatched: "시작 전",
    accepted: "시작 전",
    blocked: "막힘",
    verifying: "확인 기다림",
    verified: "확인 완료",
    done: "완료",
    human_closed: "마감됨",
    cancelled: "취소됨",
  };

  const PRIORITY_LABELS = {
    p0: "긴급",
    p1: "중요",
    p2: "보통",
    p3: "낮음",
  };

  const DEVICE_STATUS_LABELS = {
    active: "연결됨",
    online: "온라인",
    offline: "오프라인",
    revoked: "해제됨",
  };

  const state = {
    profile: null,
    tasks: [],
    devices: [],
    maxDevices: MAX_DEVICES_FALLBACK,
    activeTab: "tasks",
    selectedTaskId: null,
    taskDetails: new Map(),
    commentDrafts: new Map(),
    blockDrafts: new Map(),
    blockFormOpenFor: null,
    lastNoticeByTask: new Map(),
    primaryActionSpec: null,
    closedVisibleCount: CLOSED_PAGE_SIZE,
    detailReqSeq: 0,
    detailLatestSeqByTask: new Map(),
    signedOut: false,
    loadedOnce: false,
    loadStartedAt: Date.now(),
    slowHintTimerId: null,
    refreshInFlight: false,
    lastRefreshedAt: 0,
    lastFocusedBeforeDrawer: null,
    lastFocusedTaskId: null,
    pollTimerId: null,
  };

  const $ = (id) => document.getElementById(id);

  function el(tag, className, text) {
    const node = document.createElement(tag);
    if (className) node.className = className;
    if (text !== undefined && text !== null) node.textContent = String(text);
    return node;
  }

  function showError(id, msg) {
    const node = $(id);
    if (!node) return;
    if (!msg) {
      node.replaceChildren();
      node.hidden = true;
      return;
    }
    node.textContent = String(msg);
    node.hidden = false;
  }

  function describeHubDisconnectKo(err, opts = {}) {
    const rawDetail = (typeof err === "string"
      ? err
      : (err && typeof err.message === "string" ? err.message : String(err || ""))).trim();
    const statusNum = (err && typeof err === "object" && err.status !== undefined && err.status !== null && err.status !== "")
      ? Number(err.status)
      : NaN;
    const isOffline = typeof navigator !== "undefined" && navigator.onLine === false;
    const is5xx = (Number.isFinite(statusNum) && statusNum >= 500 && statusNum < 600)
      || /\bHTTP\s*5\d{2}\b|\b50[0-9]\b|\b5[1-9]\d\b/i.test(rawDetail);
    let headline = "허브 컴퓨터가 응답하지 않아요";
    if (isOffline) headline = "인터넷이 끊겼어요";
    else if (is5xx) headline = "허브에 문제가 생겼어요";

    const nowMs = Number.isFinite(Number(opts.nowMs)) ? Number(opts.nowMs) : Date.now();
    const lastOkAt = Number(opts.lastOkAt ?? state.lastRefreshedAt ?? 0);
    let snapshotLabel = "";
    let snapshotTitle = "";
    if (Number.isFinite(lastOkAt) && lastOkAt > 0) {
      const elapsed = formatElapsedKo(Math.max(0, nowMs - lastOkAt), "ms");
      snapshotLabel = elapsed === "방금" ? "방금 모습" : `${elapsed} 전 모습`;
      snapshotTitle = formatDateTime(lastOkAt);
    }
    return {
      headline,
      snapshotLabel,
      snapshotTitle,
      retryNotice: "잠시 뒤 자동으로 다시 시도해요.",
      rawDetail,
    };
  }

  function showDisconnectError(id, err, opts = {}) {
    const node = $(id);
    if (!node) return;
    const info = describeHubDisconnectKo(err, opts);
    const wrap = el("span", "pt-disconnect-msg");
    wrap.setAttribute("role", "status");
    wrap.setAttribute("aria-live", "polite");

    const main = el("span", "pt-disconnect-main");
    main.appendChild(el("strong", "", info.headline));
    if (info.snapshotLabel) {
      main.appendChild(document.createTextNode(" · "));
      const snap = el("span", "tabular-nums", info.snapshotLabel);
      if (info.snapshotTitle) snap.title = info.snapshotTitle;
      main.appendChild(snap);
    }
    main.appendChild(document.createTextNode(` · ${info.retryNotice}`));
    wrap.appendChild(main);

    if (info.rawDetail) {
      const details = el("details", "pt-disconnect-details");
      details.appendChild(el("summary", "", "자세히"));
      details.appendChild(el("code", "mono", info.rawDetail));
      wrap.appendChild(details);
    }
    node.replaceChildren(wrap);
    node.hidden = false;
  }

  function clearSlowLoadHintTimer() {
    if (state.slowHintTimerId !== null) {
      clearTimeout(state.slowHintTimerId);
      state.slowHintTimerId = null;
    }
  }

  function ensureSlowLoadHint() {
    const skel = $("loadingSkeleton");
    if (!skel || state.loadedOnce) return;
    skel.classList.add("pt-skeleton");
    skel.setAttribute("aria-busy", "true");
    let hint = skel.querySelector("[data-skel-slow-hint='1']");
    if (!hint) {
      hint = el("p", "pt-skel-hint", "자료를 불러오는 중이에요. 연결 상태를 확인하고 있어요.");
      hint.dataset.skelSlowHint = "1";
      hint.setAttribute("role", "status");
      hint.setAttribute("aria-live", "polite");
      hint.hidden = true;
      skel.appendChild(hint);
    }
    clearSlowLoadHintTimer();
    const elapsed = Math.max(0, Date.now() - state.loadStartedAt);
    const remaining = Math.max(0, 5000 - elapsed);
    if (remaining === 0) {
      hint.hidden = false;
      return;
    }
    state.slowHintTimerId = window.setTimeout(() => {
      state.slowHintTimerId = null;
      if (!state.loadedOnce && hint) hint.hidden = false;
    }, remaining);
  }

  function showNotice(id, msg) {
    const node = $(id);
    if (!node) return;
    if (!msg) {
      node.textContent = "";
      node.hidden = true;
      return;
    }
    node.textContent = String(msg);
    node.hidden = false;
  }

  function taskIdOf(task) {
    if (!task || typeof task !== "object") return "";
    return String(task.task_id ?? task.id ?? "");
  }

  function shortTaskId(id) {
    const str = String(id || "").trim();
    if (!str) return "";
    return `#${str.length > 6 ? str.slice(-5) : str}`;
  }

  function groupForStatus(status) {
    const normalized = String(status || "queued").trim().toLowerCase();
    if (CLOSED_STATUSES.has(normalized)) return "closed";
    return STATUS_GROUPS[normalized] ? STATUS_GROUPS[normalized].key : "waiting";
  }

  function labelForStatus(status) {
    const normalized = String(status || "queued").trim().toLowerCase();
    if (STATUS_LABELS[normalized]) return STATUS_LABELS[normalized];
    if (normalized && /^[a-z0-9_]+$/.test(normalized)) return "기타 상태";
    return normalized || "기다리는 중";
  }

  function labelForPriority(priority) {
    const raw = String(priority || "").trim();
    if (!raw) return "";
    return PRIORITY_LABELS[raw.toLowerCase()] || raw;
  }

  function labelForDeviceStatus(status) {
    const raw = String(status || "").trim();
    if (!raw) return "";
    return DEVICE_STATUS_LABELS[raw.toLowerCase()] || raw;
  }

  function withSubjectParticle(name) {
    const str = String(name || "").trim();
    if (!str) return "내 에이전트가";
    const lastChar = str.charCodeAt(str.length - 1);
    if (lastChar >= 0xac00 && lastChar <= 0xd7a3) {
      const hasBatchim = (lastChar - 0xac00) % 28 !== 0;
      return `${str}${hasBatchim ? "이" : "가"}`;
    }
    return `${str}가`;
  }

  function isAssignedToAgent(task) {
    if (!task || typeof task !== "object") return false;
    const kind = String(task.assignee_kind || "").trim().toLowerCase();
    if (kind === "agent") return true;
    const assigneeId = String(task.assignee_id || "").trim();
    if (!assigneeId) return false;
    const myPersonId = String(state.profile?.personId || "").trim();
    if (myPersonId) return assigneeId !== myPersonId;
    return kind !== "human";
  }

  function getAgentDisplayName(task) {
    const explicit = String(task?.assignee_name || "").trim();
    if (explicit) return explicit;
    const assigneeId = String(task?.assignee_id || "").trim();
    if (assigneeId) {
      const matched = state.devices.find((d) => d && String(d.host_id || "") === assigneeId);
      const devName = String(matched?.display_name || matched?.computer_name || matched?.name || "").trim();
      if (devName) return devName;
    }
    return "내 에이전트";
  }

  function parseTimestamp(value) {
    if (value === null || value === undefined || value === "") return null;
    if (typeof value === "number" && Number.isFinite(value)) {
      return value < 1e12 ? value * 1000 : value;
    }
    if (typeof value === "string") {
      const trimmed = value.trim();
      if (!trimmed) return null;
      if (/^\d+$/.test(trimmed)) {
        const n = Number(trimmed);
        return n < 1e12 ? n * 1000 : n;
      }
      const parsed = Date.parse(trimmed);
      return Number.isNaN(parsed) ? null : parsed;
    }
    return null;
  }

  function formatDate(value) {
    const ms = parseTimestamp(value);
    if (ms === null) return "-";
    const d = new Date(ms);
    const y = d.getFullYear();
    const m = String(d.getMonth() + 1).padStart(2, "0");
    const day = String(d.getDate()).padStart(2, "0");
    return `${y}-${m}-${day}`;
  }

  function formatDateTime(value) {
    const ms = parseTimestamp(value);
    if (ms === null) return "";
    const d = new Date(ms);
    const y = d.getFullYear();
    const m = String(d.getMonth() + 1).padStart(2, "0");
    const day = String(d.getDate()).padStart(2, "0");
    const hh = String(d.getHours()).padStart(2, "0");
    const mm = String(d.getMinutes()).padStart(2, "0");
    return `${y}-${m}-${day} ${hh}:${mm}`;
  }

  function formatClock(ms) {
    const d = new Date(ms);
    const hh = String(d.getHours()).padStart(2, "0");
    const mm = String(d.getMinutes()).padStart(2, "0");
    return `${hh}:${mm}`;
  }

  function formatDueKo(value, nowMs = Date.now()) {
    const dueMs = parseTimestamp(value);
    if (dueMs === null) return "";
    const d = new Date(dueMs);
    const n = new Date(Number.isFinite(Number(nowMs)) ? Number(nowMs) : Date.now());
    if (Number.isNaN(d.getTime()) || Number.isNaN(n.getTime())) return "";
    const dueDay = Math.round(Date.UTC(d.getFullYear(), d.getMonth(), d.getDate()) / 86400000);
    const nowDay = Math.round(Date.UTC(n.getFullYear(), n.getMonth(), n.getDate()) / 86400000);
    const diff = dueDay - nowDay;
    if (diff === 0) return "오늘";
    if (diff === 1) return "내일";
    if (diff >= 2 && diff <= 7) return `${diff}일 남음`;
    if (diff > 7) return `${d.getMonth() + 1}월 ${d.getDate()}일`;
    if (diff === -1) return "어제 마감";
    return `${Math.abs(diff)}일 지남`;
  }

  function formatElapsedKo(msOrMinutes, opts = null) {
    if (msOrMinutes === null || msOrMinutes === undefined || msOrMinutes === "" || typeof msOrMinutes === "boolean") return "";
    const explicitUnit = (opts === "min" || opts === "minutes" || (opts && opts.unit === "minutes"))
      ? "minutes"
      : ((opts === "ms" || (opts && opts.unit === "ms")) ? "ms" : "");
    let ms = NaN;
    if (typeof msOrMinutes === "object") {
      if (msOrMinutes.minutes !== undefined && msOrMinutes.minutes !== null && msOrMinutes.minutes !== "") {
        ms = Number(msOrMinutes.minutes) * 60000;
      } else if (msOrMinutes.ms !== undefined && msOrMinutes.ms !== null && msOrMinutes.ms !== "") {
        ms = Number(msOrMinutes.ms);
      }
    } else {
      const n = Number(msOrMinutes);
      if (Number.isFinite(n)) {
        if (explicitUnit === "minutes") ms = n * 60000;
        else if (explicitUnit === "ms") ms = n;
        else ms = n >= 10000 ? n : n * 60000;
      }
    }
    if (!Number.isFinite(ms)) return "";
    const clamped = Math.max(0, ms);
    const mins = Math.floor(clamped / 60000);
    if (mins < 1) return "방금";
    if (mins < 60) return `${mins}분`;
    const hrs = Math.floor(mins / 60);
    if (hrs < 24) return `${hrs}시간`;
    return `${Math.floor(hrs / 24)}일`;
  }

  function formatDueLabelForCard(value) {
    const label = formatDueKo(value);
    if (!label) return "";
    if (label === "어제 마감" || label.endsWith("남음") || label.endsWith("지남")) return label;
    return `마감 ${label}`;
  }

  function formatRelativeKo(value) {
    const ms = parseTimestamp(value);
    if (ms === null) return "";
    const diffMs = Math.max(0, Date.now() - ms);
    if (diffMs >= 7 * 86400000) return formatDateTime(ms);
    const elapsed = formatElapsedKo(diffMs, "ms");
    return elapsed === "방금" ? "방금" : `${elapsed} 전`;
  }

  function isTaskOverdue(task) {
    const status = String(task?.status || "").toLowerCase();
    if (CLOSED_STATUSES.has(status) || status === "verified") {
      return false;
    }
    const dueMs = parseTimestamp(task?.due_at ?? task?.due_date);
    if (dueMs === null) return false;
    return dueMs < Date.now();
  }

  function parseAcceptanceCriteria(task) {
    const raw = task?.acceptance_criteria ?? task?.acceptance_criteria_json;
    let items = [];
    if (Array.isArray(raw)) {
      items = raw;
    } else if (typeof raw === "string" && raw.trim()) {
      try {
        const parsed = JSON.parse(raw);
        if (Array.isArray(parsed)) items = parsed;
      } catch {
        items = raw
          .split(/\r?\n/)
          .map((line) => line.replace(/^[-*]\s+/, "").trim())
          .filter(Boolean);
      }
    }
    return items
      .map((item) => {
        if (typeof item === "string") {
          return { text: item, done: false };
        }
        if (item && typeof item === "object") {
          return {
            text: String(item.text ?? item.label ?? item.title ?? item.criterion ?? ""),
            done: Boolean(item.done ?? item.checked ?? item.passed),
          };
        }
        return null;
      })
      .filter((item) => item && item.text.trim());
  }

  function isOwnerActorToken(value) {
    const lower = String(value || "").trim().toLowerCase().replace(/님$/, "");
    return lower === "human" || lower === "owner" || lower === "human-undo";
  }

  function resolveActorName(rawActor, explicitName, actorNames) {
    const raw = String(rawActor || "").trim();
    const explicit = String(explicitName || "").trim();
    if (isOwnerActorToken(raw) || isOwnerActorToken(explicit)) return "대표";
    if (explicit) return explicit;
    if (raw && actorNames && typeof actorNames === "object" && actorNames[raw]) {
      const mapped = String(actorNames[raw]).trim();
      if (isOwnerActorToken(mapped)) return "대표";
      if (mapped) return mapped;
    }
    const lower = raw.toLowerCase();
    if (!raw || lower === "teamd" || lower === "system") return "시스템";
    if (state.profile?.personId && raw === state.profile.personId) {
      return state.profile.displayName || "나";
    }
    const dev = state.devices.find((d) => d && String(d.host_id || "") === raw);
    if (dev) {
      const devName = String(dev.display_name || dev.computer_name || dev.name || "").trim();
      if (devName) return devName;
    }
    if (/^PER-/i.test(raw)) return "팀원";
    return raw;
  }

  function parseBlockedWorklogText(rawBody) {
    const text = String(rawBody || "").trim();
    const match = text.match(/^Blocked\s*전이\s*:\s*([\s\S]*)$/i);
    if (!match) return null;
    const rest = match[1].trim();
    if (!rest || /^'?[^']+'?\s*상태에서\s*blocked로\s*변경되었습니다\.?$/i.test(rest)) {
      return { reason: "" };
    }
    return { reason: rest };
  }

  function formatBlockedMessage(who, reason) {
    const cleanReason = String(reason || "").trim();
    return cleanReason
      ? `${who}님이 막힘으로 바꿨어요: ${cleanReason}`
      : `${who}님이 막힘으로 바꿨어요`;
  }

  function parseAuditDetail(rawDetail) {
    if (rawDetail && typeof rawDetail === "object") return rawDetail;
    if (typeof rawDetail === "string") {
      const trimmed = rawDetail.trim();
      if (!trimmed) return null;
      if (trimmed.startsWith("{") || trimmed.startsWith("[")) {
        try {
          const parsed = JSON.parse(trimmed);
          return parsed && typeof parsed === "object" ? parsed : null;
        } catch {
          return null;
        }
      }
      return trimmed;
    }
    return null;
  }

  function formatAuditMeta(entry, actorLabel, actorNames) {
    const event = String(entry?.event || "").trim().toLowerCase();
    const detail = parseAuditDetail(entry?.detail);
    const detailObj = detail && typeof detail === "object" && !Array.isArray(detail) ? detail : null;
    const who = actorLabel || "시스템";
    const rawActorLower = String(entry?.actor ?? entry?.author ?? entry?.created_by ?? "").trim().toLowerCase();

    if (event === "transition") {
      const from = String(detailObj?.from || entry?.from_status || "").trim().toLowerCase();
      const to = String(detailObj?.to || entry?.to_status || entry?.status || "").trim().toLowerCase();
      const reason = String(detailObj?.reason || detailObj?.block_reason || detailObj?.close_reason || "").trim();
      if (to === "running") return { body: `${who}님이 시작했어요`, event, toStatus: to, blockReason: "" };
      if (to === "verifying") {
        if (rawActorLower === "human-undo" || from === "done" || from === "human_closed") {
          return {
            body: `${who}님이 완료를 되돌려 팀원 확인 대기로 바꿨어요`,
            event,
            toStatus: to,
            blockReason: "",
          };
        }
        return { body: `${who}님이 확인을 요청했어요`, event, toStatus: to, blockReason: "" };
      }
      if (to === "blocked") {
        return {
          body: formatBlockedMessage(who, reason),
          event,
          toStatus: to,
          blockReason: reason,
        };
      }
      if (to === "queued" || to === "requeued") {
        return { body: `${who}님이 대기로 돌렸어요`, event, toStatus: to, blockReason: "" };
      }
      if (to === "verified") {
        return { body: `${who}님이 확인을 마쳤어요`, event, toStatus: to, blockReason: "" };
      }
      if (to === "done" || to === "human_closed") {
        return { body: `${who}님이 마감했어요`, event, toStatus: to, blockReason: "" };
      }
      if (to === "cancelled") {
        return { body: `${who}님이 취소했어요`, event, toStatus: to, blockReason: "" };
      }
      if (to) {
        return {
          body: `${who}님이 상태를 '${labelForStatus(to)}'(으)로 바꿨어요`,
          event,
          toStatus: to,
          blockReason: "",
        };
      }
      return { body: `${who}님이 상태를 바꿨어요`, event, toStatus: to, blockReason: "" };
    }
    if (event === "handed_to_agent") {
      const toHost = String(detailObj?.to_host_id || detailObj?.host_id || "").trim();
      const devName = toHost
        ? resolveActorName(toHost, detailObj?.to_host_name || detailObj?.device_name, actorNames)
        : "내 에이전트";
      return { body: `${who}님이 ${devName}에 맡겼어요`, event, toStatus: "", blockReason: "" };
    }
    if (event === "created" || event === "task_created") {
      return { body: `${who}님이 할일을 만들었어요`, event, toStatus: "", blockReason: "" };
    }
    if (event === "assigned" || event === "human_assigned") {
      return { body: `${who}님이 담당을 바꿨어요`, event, toStatus: "", blockReason: "" };
    }
    if (event === "proposal_approved") {
      return { body: `${who}님이 제안을 승인했어요`, event, toStatus: "", blockReason: "" };
    }
    if (typeof detail === "string" && detail.trim()) {
      const parsedBlocked = parseBlockedWorklogText(detail);
      if (parsedBlocked) {
        return {
          body: formatBlockedMessage(who, parsedBlocked.reason),
          event,
          toStatus: "blocked",
          blockReason: parsedBlocked.reason,
        };
      }
      return { body: detail.trim(), event, toStatus: "", blockReason: "" };
    }
    const fallbackEvents = {
      comment_added: `${who}님이 댓글을 남겼어요`,
      updated: `${who}님이 할일을 수정했어요`,
      reopened: `${who}님이 할일을 다시 열었어요`,
      closed: `${who}님이 할일을 마감했어요`,
      verified: `${who}님이 확인을 마쳤어요`,
    };
    if (fallbackEvents[event]) {
      return { body: fallbackEvents[event], event, toStatus: "", blockReason: "" };
    }
    return { body: `${who}님이 변경 사항을 남겼어요`, event, toStatus: "", blockReason: "" };
  }

  function sameTimelineActor(a, b) {
    if (a.rawActor && b.rawActor) {
      if (a.rawActor === b.rawActor) return true;
      if (isOwnerActorToken(a.rawActor) && isOwnerActorToken(b.rawActor)) return true;
    }
    return Boolean(a.author && b.author && a.author === b.author);
  }

  function parseTimeline(task) {
    const actorNames = task?.actor_names && typeof task.actor_names === "object" ? task.actor_names : {};
    const hasComments = Array.isArray(task?.comments) && task.comments.length > 0;
    const hasAudit = Array.isArray(task?.audit) && task.audit.length > 0;
    const rawEntries = [];

    if (Array.isArray(task?.comments)) {
      for (const c of task.comments) {
        if (c && typeof c === "object") rawEntries.push({ kind: "comment", entry: c });
      }
    }
    if (Array.isArray(task?.audit)) {
      for (const a of task.audit) {
        if (a && typeof a === "object") rawEntries.push({ kind: "audit", entry: a });
      }
    }
    if (!hasComments && !hasAudit) {
      if (Array.isArray(task?.timeline)) {
        for (const t of task.timeline) {
          if (t && typeof t === "object") {
            const kind = t.event && t.body === undefined && t.text === undefined && t.message === undefined
              ? "audit"
              : "comment";
            rawEntries.push({ kind, entry: t });
          }
        }
      } else if (Array.isArray(task?.events)) {
        for (const e of task.events) {
          if (e && typeof e === "object") rawEntries.push({ kind: "audit", entry: e });
        }
      }
    }

    const normalized = rawEntries
      .map(({ kind, entry }) => {
        const rawActor = String(entry.actor ?? entry.author ?? entry.created_by ?? "").trim();
        const explicitName = entry.author_name ?? entry.actor_name ?? "";
        const author = resolveActorName(rawActor, explicitName, actorNames);
        const entryKind = String(entry.entry_kind || "").trim().toLowerCase();
        const treatAsAudit =
          kind === "audit" ||
          (Boolean(entry.event) && entry.body === undefined && entry.text === undefined && entry.message === undefined);
        let itemKind = treatAsAudit ? "audit" : "comment";
        let body = "";
        let blockReason = "";
        let isBlockedEvent = false;
        let isBlockedWorklog = false;
        let isBlockerComment = false;

        if (treatAsAudit) {
          const formatted = formatAuditMeta(entry, author, actorNames);
          body = formatted.body;
          if (formatted.toStatus === "blocked") {
            isBlockedEvent = true;
            blockReason = formatted.blockReason;
          }
        } else {
          const rawBody = entry.body ?? entry.text ?? entry.message ?? "";
          if (typeof rawBody === "object") {
            const formatted = formatAuditMeta(entry, author, actorNames);
            body = formatted.body;
            itemKind = "audit";
            if (formatted.toStatus === "blocked") {
              isBlockedEvent = true;
              blockReason = formatted.blockReason;
            }
          } else {
            body = String(rawBody).trim();
            const parsedWorklog = entryKind === "worklog" || !entryKind
              ? parseBlockedWorklogText(body)
              : null;
            if (parsedWorklog) {
              itemKind = "audit";
              isBlockedWorklog = true;
              blockReason = parsedWorklog.reason;
              body = formatBlockedMessage(author, blockReason);
            } else if (entryKind === "blocker") {
              isBlockerComment = true;
              blockReason = body;
            }
          }
        }

        if (!body || body === "[object Object]") return null;
        const at = entry.created_at ?? entry.at ?? entry.timestamp ?? null;
        return {
          kind: itemKind,
          author,
          rawActor,
          body,
          at,
          ms: parseTimestamp(at) ?? 0,
          blockReason,
          isBlockedEvent,
          isBlockedWorklog,
          isBlockerComment,
        };
      })
      .filter(Boolean)
      .sort((a, b) => {
        if (a.ms !== b.ms) return a.ms - b.ms;
        const rank = (x) => (x.isBlockedEvent ? 0 : x.isBlockedWorklog ? 1 : x.isBlockerComment ? 2 : 3);
        return rank(a) - rank(b);
      });

    const seen = new Set();
    const blockedEvents = [];
    const result = [];

    for (const item of normalized) {
      if (item.isBlockedWorklog) {
        const matched = blockedEvents.find(
          (ev) =>
            Math.abs(ev.ms - item.ms) <= BLOCK_DEDUPE_WINDOW_MS &&
            sameTimelineActor(ev, item) &&
            (!item.blockReason || !ev.blockReason || ev.blockReason === item.blockReason),
        );
        if (matched) {
          if (!matched.blockReason && item.blockReason) {
            matched.blockReason = item.blockReason;
            matched.body = formatBlockedMessage(matched.author, item.blockReason);
          }
          continue;
        }
      } else if (item.isBlockerComment) {
        const matched = blockedEvents.find(
          (ev) =>
            Math.abs(ev.ms - item.ms) <= BLOCK_DEDUPE_WINDOW_MS &&
            sameTimelineActor(ev, item) &&
            (!ev.blockReason || ev.blockReason === item.blockReason),
        );
        if (matched) {
          if (!matched.blockReason && item.blockReason) {
            matched.blockReason = item.blockReason;
            matched.body = formatBlockedMessage(matched.author, item.blockReason);
          }
          continue;
        }
      }

      const key = `${item.kind}|${item.author}|${item.at || ""}|${item.body}`;
      if (seen.has(key)) continue;
      seen.add(key);

      if (item.isBlockedEvent || item.isBlockedWorklog) {
        blockedEvents.push(item);
      }
      result.push(item);
    }

    return result;
  }

  function getBlockedReason(task) {
    const raw =
      task?.block_reason ??
      task?.blocked_reason ??
      task?.blocker_reason ??
      task?.reason ??
      (String(task?.status || "").toLowerCase() === "blocked" ? task?.close_reason : "") ??
      "";
    return String(raw || "").trim();
  }

  function hasConnectedAgentDevice() {
    return state.devices.some((d) => {
      if (!d || typeof d !== "object") return false;
      const st = String(d.status || "active").trim().toLowerCase();
      return st !== "revoked";
    });
  }

  function parseDependsOn(task) {
    const raw = task?.depends_on;
    if (Array.isArray(raw)) return raw;
    if (typeof raw === "string" && raw.trim()) {
      try {
        const parsed = JSON.parse(raw);
        if (Array.isArray(parsed)) return parsed;
      } catch {
        return raw.split(",").map((s) => s.trim()).filter(Boolean);
      }
    }
    return [];
  }

  function getUnresolvedDependencyInfo(task, taskMap) {
    const deps = parseDependsOn(task);
    if (!deps.length) return null;
    const statusLower = String(task?.status || "queued").trim().toLowerCase();
    const isPreStart = PRE_START_STATUSES.has(statusLower);

    let hasUnresolved = false;
    let firstSafeLabel = "";

    for (const dep of deps) {
      if (dep === null || dep === undefined) continue;
      if (typeof dep === "object") {
        const depStatus = String(dep.status || "").trim().toLowerCase();
        if (depStatus && CLOSED_STATUSES.has(depStatus)) continue;
        if (!depStatus && !isPreStart) continue;
        hasUnresolved = true;
        if (!firstSafeLabel) {
          const candidate = String(dep.title ?? dep.label ?? "").trim();
          if (candidate && !/outside your projects/i.test(candidate)) {
            firstSafeLabel = candidate;
          }
        }
        continue;
      }
      const depStr = String(dep).trim();
      if (!depStr) continue;
      if (/\(cancelled\)$/i.test(depStr)) continue;

      if (taskMap && taskMap.has(depStr)) {
        const depTask = taskMap.get(depStr);
        const depStatus = String(depTask?.status || "").trim().toLowerCase();
        if (!CLOSED_STATUSES.has(depStatus)) {
          hasUnresolved = true;
          if (!firstSafeLabel) {
            firstSafeLabel = String(depTask?.title || "").trim();
          }
        }
        continue;
      }

      // Masked or external dependency (never reveal internal IDs or private text).
      if (isPreStart) {
        hasUnresolved = true;
      }
    }

    if (!hasUnresolved) return null;
    return {
      reason: firstSafeLabel ? `앞선 일 끝나는 중 · ${firstSafeLabel}` : "앞선 일 끝나는 중",
    };
  }

  function classifyTaskSection(task, taskMap) {
    const statusLower = String(task?.status || "queued").trim().toLowerCase();
    if (CLOSED_STATUSES.has(statusLower)) {
      return { section: "closed", waitingReason: "" };
    }
    if (OWNER_REVIEW_STATUSES.has(statusLower)) {
      return {
        section: "waiting_others",
        waitingReason: statusLower === "verified" ? "대표님 확인 완료 · 마감 기다림" : "대표님 확인 기다림",
      };
    }
    const depInfo = getUnresolvedDependencyInfo(task, taskMap);
    if (depInfo) {
      return { section: "waiting_others", waitingReason: depInfo.reason };
    }
    return { section: "todo", waitingReason: "" };
  }

  function getPrimaryActionSpec(statusLower) {
    if (CLOSED_STATUSES.has(statusLower) || OWNER_REVIEW_STATUSES.has(statusLower)) {
      return null;
    }
    if (statusLower === "running") {
      return {
        label: "다 했어요",
        payload: { status: "verifying" },
        notice: OWNER_CONFIRM_NOTICE,
      };
    }
    if (statusLower === "blocked") {
      return {
        label: "다시 시작하기",
        payload: { status: "running" },
        notice: "다시 시작했습니다.",
      };
    }
    return {
      label: "시작하기",
      payload: { status: "running" },
      notice: "할일을 시작했습니다.",
    };
  }

  function mergeTaskData(listTask) {
    const id = taskIdOf(listTask);
    const detail = state.taskDetails.get(id);
    if (!detail) return listTask;
    return {
      ...detail,
      ...listTask,
      depends_on: Array.isArray(listTask.depends_on) && listTask.depends_on.length
        ? listTask.depends_on
        : detail.depends_on,
      description: listTask.description || detail.description || "",
      acceptance_criteria: listTask.acceptance_criteria ?? detail.acceptance_criteria,
      acceptance_criteria_json: listTask.acceptance_criteria_json ?? detail.acceptance_criteria_json,
      comments: Array.isArray(listTask.comments) && listTask.comments.length
        ? listTask.comments
        : detail.comments,
      audit: Array.isArray(listTask.audit) && listTask.audit.length
        ? listTask.audit
        : detail.audit,
      evidence: Array.isArray(listTask.evidence) && listTask.evidence.length
        ? listTask.evidence
        : detail.evidence,
      timeline: Array.isArray(listTask.timeline) && listTask.timeline.length
        ? listTask.timeline
        : detail.timeline,
      actor_names: listTask.actor_names && typeof listTask.actor_names === "object"
        ? { ...(detail.actor_names || {}), ...listTask.actor_names }
        : detail.actor_names,
      return_feedback: String(listTask.status || detail.status || "").toLowerCase() === "running"
        ? (listTask.return_feedback ?? detail.return_feedback ?? null)
        : null,
    };
  }

  function findTaskById(id) {
    const found = state.tasks.find((t) => taskIdOf(t) === id);
    if (found) return mergeTaskData(found);
    return state.taskDetails.get(id) || null;
  }

  async function apiFetch(url, options = {}) {
    const init = {
      credentials: "same-origin",
      headers: {
        Accept: "application/json",
        ...(options.body ? { "Content-Type": "application/json" } : {}),
        ...(options.headers || {}),
      },
      ...options,
    };
    const resp = await fetch(url, init);
    const data = await resp.json().catch(() => null);
    return { ok: resp.ok, status: resp.status, data };
  }

  function errorTextFrom(data, fallback) {
    if (data && typeof data === "object") {
      if (typeof data.error === "string" && data.error.trim()) return data.error.trim();
      if (typeof data.message === "string" && data.message.trim()) return data.message.trim();
    }
    return fallback;
  }

  function setSignedOut(message) {
    clearSlowLoadHintTimer();
    state.signedOut = true;
    closeDrawer({ skipFocusRestore: true });
    $("workspaceView").hidden = true;
    $("authView").hidden = false;
    $("authMessage").textContent =
      message || "초대 링크로 다시 접속하거나 대표에게 새 초대 링크를 요청해 주세요.";
    $("greetingHeading").textContent = "내 할일";
    $("summaryLine").textContent = "로그인이 필요합니다";
    $("refreshStatus").textContent = "";
    $("logoutBtn").hidden = true;
    $("refreshBtn").hidden = true;
  }

  function setSignedIn() {
    state.signedOut = false;
    $("workspaceView").hidden = false;
    $("authView").hidden = true;
    $("logoutBtn").hidden = false;
    $("refreshBtn").hidden = false;
  }

  function switchTab(tab) {
    state.activeTab = tab === "devices" ? "devices" : "tasks";
    const isTasks = state.activeTab === "tasks";
    $("tabTasks").setAttribute("aria-selected", String(isTasks));
    $("tabDevices").setAttribute("aria-selected", String(!isTasks));
    $("panelTasks").hidden = !isTasks;
    $("panelDevices").hidden = isTasks;
  }

  function applyProfile(data) {
    if (!data || typeof data !== "object") return;
    const person = data.person && typeof data.person === "object" ? data.person : data;
    const displayName = String(person.display_name ?? person.name ?? data.display_name ?? data.name ?? "").trim();
    state.profile = {
      displayName: displayName || "팀원",
      personId: String(person.person_id ?? data.person_id ?? ""),
    };
    if (Number.isFinite(Number(data.max_devices)) && Number(data.max_devices) > 0) {
      state.maxDevices = Number(data.max_devices);
    }
    if (Array.isArray(data.devices)) {
      state.devices = data.devices;
    }
    $("greetingHeading").textContent = `안녕하세요, ${state.profile.displayName}님`;
    document.title = `${state.profile.displayName}님의 할일 — peers-team`;
  }

  function renderTaskCard(task, classification = { section: "closed", waitingReason: "" }) {
    const id = taskIdOf(task);
    const groupKey = groupForStatus(task.status);
    const overdue = isTaskOverdue(task);
    const btn = el("button", `task-card is-${groupKey}`);
    btn.type = "button";
    btn.dataset.taskId = id;
    if (state.selectedTaskId === id) {
      btn.classList.add("is-selected");
    }

    const top = el("div", "task-card-top");
    if (classification.section === "todo") {
      top.appendChild(el("span", `task-status-chip is-${groupKey}`, labelForStatus(task.status)));
    } else if (groupKey === "closed") {
      top.appendChild(el("span", "task-meta-chip", labelForStatus(task.status)));
    }
    if (id) {
      const idSpan = el("span", "task-id-mono", shortTaskId(id));
      idSpan.title = id;
      top.appendChild(idSpan);
    }
    if (overdue) top.appendChild(el("span", "overdue-badge", "기한 지남"));
    if (task.priority) top.appendChild(el("span", "task-meta-chip", labelForPriority(task.priority)));
    const scope = String(task.project_name || task.project_id || "").trim();
    if (scope) top.appendChild(el("span", "task-meta-chip", scope));
    btn.appendChild(top);

    btn.appendChild(el("div", "task-card-title", String(task.title || "(제목 없음)")));

    if (classification.section === "waiting_others" && classification.waitingReason) {
      const reasonEl = el("div", "task-waiting-reason", classification.waitingReason);
      reasonEl.title = classification.waitingReason;
      btn.appendChild(reasonEl);
    }

    const blockedReason = groupKey === "blocked" ? getBlockedReason(task) : "";
    if (blockedReason) {
      btn.appendChild(el("div", "task-reason-preview", `막힌 이유: ${blockedReason}`));
    }

    const foot = el("div", "task-card-foot");
    const dueVal = task.due_at ?? task.due_date;
    if (dueVal !== null && dueVal !== undefined && dueVal !== "") {
      const dueClass = overdue ? "task-meta-due is-overdue tabular-nums" : "task-meta-due tabular-nums";
      const dueText = formatDueLabelForCard(dueVal) || `마감 ${formatDate(dueVal)}`;
      const dueSpan = el("span", dueClass, dueText);
      const exactDue = formatDateTime(dueVal);
      if (exactDue) dueSpan.title = exactDue;
      foot.appendChild(dueSpan);
    }
    const areaName = String(task.area_name || task.area_id || "").trim();
    if (areaName) foot.appendChild(el("span", "", areaName));
    if (isAssignedToAgent(task)) {
      foot.appendChild(el("span", "task-meta-chip", `에이전트: ${getAgentDisplayName(task)}`));
    }
    if (foot.childNodes.length > 0) {
      btn.appendChild(foot);
    }

    btn.addEventListener("click", () => {
      openTaskDrawer(id, btn);
    });
    return btn;
  }

  function isImeComposing(e) {
    if (!e) return false;
    return Boolean(e.isComposing || e.keyCode === 229 || e.which === 229);
  }

  function cssEscMe(s) {
    return typeof CSS !== "undefined" && typeof CSS.escape === "function"
      ? CSS.escape(String(s || ""))
      : String(s || "").replace(/["\\]/g, "\\$&");
  }

  function isFocusableVisibleMe(node) {
    if (!node || !node.isConnected || node.disabled || node.hidden) return false;
    if (node.getAttribute && node.getAttribute("aria-hidden") === "true") return false;
    if (node.closest && node.closest("[hidden]")) return false;
    if (typeof node.getClientRects === "function" && node.getClientRects().length === 0) return false;
    return typeof node.focus === "function";
  }

  function getPageScrollTop() {
    if (typeof window !== "undefined" && typeof window.scrollY === "number") {
      return Math.max(0, window.scrollY);
    }
    const se = document.scrollingElement || document.documentElement;
    return se ? Math.max(0, se.scrollTop || 0) : 0;
  }

  function restorePageScrollTop(y) {
    if (typeof y !== "number" || !Number.isFinite(y)) return;
    if (Math.abs(getPageScrollTop() - y) < 1) return;
    if (typeof window !== "undefined" && typeof window.scrollTo === "function") {
      window.scrollTo({ top: y, behavior: "auto" });
    } else {
      const se = document.scrollingElement || document.documentElement;
      if (se) se.scrollTop = y;
    }
  }

  function captureTaskFocusSnapshot() {
    const panel = $("panelTasks");
    const drawer = $("taskDrawer");
    if (!panel || panel.hidden || (drawer && !drawer.hidden)) return null;
    const ae = document.activeElement;
    if (!ae || ae === document.body || ae === document.documentElement || !panel.contains(ae)) {
      return null;
    }
    const taskId = ae.getAttribute ? (ae.getAttribute("data-task-id") || "") : "";
    const listEl = ae.closest ? ae.closest(".task-list") : null;
    let listId = "";
    let listIndex = -1;
    if (listEl && listEl.id) {
      listId = listEl.id;
      const cards = Array.from(listEl.querySelectorAll(".task-card"));
      listIndex = cards.indexOf(ae);
    }
    let selection = null;
    const tag = String(ae.tagName || "").toUpperCase();
    if (tag === "INPUT" || tag === "TEXTAREA") {
      try {
        if (typeof ae.selectionStart === "number" && typeof ae.selectionEnd === "number") {
          selection = {
            start: ae.selectionStart,
            end: ae.selectionEnd,
            direction: ae.selectionDirection || "none",
          };
        }
      } catch {}
    }
    return {
      tag,
      id: ae.id || "",
      taskId,
      listId,
      listIndex,
      ariaLabel: ae.getAttribute ? (ae.getAttribute("aria-label") || "") : "",
      selection,
    };
  }

  function restoreTaskFocusSnapshot(snap) {
    if (!snap) return;
    const panel = $("panelTasks");
    const drawer = $("taskDrawer");
    if (!panel || panel.hidden || (drawer && !drawer.hidden)) return;
    const curAe = document.activeElement;
    if (curAe && curAe !== document.body && curAe !== document.documentElement && !panel.contains(curAe)) {
      return;
    }
    let target = null;
    if (snap.id) {
      const byId = $(snap.id);
      if (byId && panel.contains(byId) && isFocusableVisibleMe(byId)) target = byId;
    }
    if (!target && snap.taskId) {
      const byTask = panel.querySelector(`.task-card[data-task-id="${cssEscMe(snap.taskId)}"]`);
      if (isFocusableVisibleMe(byTask)) target = byTask;
    }
    if (!target && snap.listId && snap.listIndex >= 0) {
      const listEl = $(snap.listId);
      if (listEl && !listEl.hidden) {
        const cards = Array.from(listEl.querySelectorAll(".task-card")).filter((c) => isFocusableVisibleMe(c));
        if (cards.length > 0) {
          target = cards[Math.min(snap.listIndex, cards.length - 1)];
        }
      }
    }
    if (!target && snap.ariaLabel) {
      const byLabel = panel.querySelector(`${snap.tag.toLowerCase()}[aria-label="${cssEscMe(snap.ariaLabel)}"]`);
      if (isFocusableVisibleMe(byLabel)) target = byLabel;
    }
    if (!target) return;
    try {
      target.focus({ preventScroll: true });
    } catch {
      try { target.focus(); } catch {}
    }
    if (
      snap.selection &&
      (target.tagName === "INPUT" || target.tagName === "TEXTAREA") &&
      String(target.tagName).toUpperCase() === snap.tag &&
      typeof target.setSelectionRange === "function"
    ) {
      try {
        const len = String(target.value || "").length;
        const s = Math.min(Math.max(0, snap.selection.start), len);
        const e = Math.min(Math.max(0, snap.selection.end), len);
        target.setSelectionRange(s, e, snap.selection.direction || "none");
      } catch {}
    }
  }

  function renderTasks() {
    const panelTasks = $("panelTasks");
    const shouldRestoreScroll = Boolean(panelTasks && !panelTasks.hidden);
    const prevScrollY = shouldRestoreScroll ? getPageScrollTop() : null;
    const focusSnap = captureTaskFocusSnapshot();

    const taskMap = new Map();
    for (const task of state.tasks) {
      const id = taskIdOf(task);
      if (id) taskMap.set(id, task);
    }

    const todoItems = [];
    const waitingOthersItems = [];
    const closedTasks = [];
    let overdueCount = 0;

    for (const task of state.tasks) {
      const cls = classifyTaskSection(task, taskMap);
      if (cls.section === "closed") {
        closedTasks.push(task);
        continue;
      }
      if (isTaskOverdue(task)) overdueCount += 1;
      if (cls.section === "waiting_others") {
        waitingOthersItems.push({ task, cls });
      } else {
        todoItems.push({ task, cls });
      }
    }

    const todoRank = (t) => {
      const st = String(t?.status || "").trim().toLowerCase();
      if (st === "running") return 0;
      if (st === "blocked") return 1;
      return 2;
    };
    todoItems.sort((a, b) => {
      const rDiff = todoRank(a.task) - todoRank(b.task);
      if (rDiff !== 0) return rDiff;
      return Number(isTaskOverdue(b.task)) - Number(isTaskOverdue(a.task));
    });

    const total = todoItems.length + waitingOthersItems.length;
    const closedCount = closedTasks.length;

    $("tabTasksCount").textContent = String(total);
    $("statTodo").textContent = String(todoItems.length);
    $("statWaitingOthers").textContent = String(waitingOthersItems.length);
    $("statClosed").textContent = String(closedCount);

    let summary = `총 ${total}건 · 할 차례 ${todoItems.length} · 다른 사람을 기다리는 중 ${waitingOthersItems.length}`;
    if (overdueCount > 0) {
      summary += ` · 기한 지남 ${overdueCount}`;
    }
    $("summaryLine").textContent = summary;

    const statsGridEl = $("statsGrid");
    if (statsGridEl) statsGridEl.hidden = false;
    $("loadingSkeleton").hidden = true;
    $("emptyAllView").hidden = total > 0 || closedCount > 0;
    $("emptyActiveNotice").hidden = !(total === 0 && closedCount > 0);
    $("taskSections").hidden = total === 0;

    $("count-todo").textContent = String(todoItems.length);
    const todoFrag = document.createDocumentFragment();
    for (const item of todoItems) {
      todoFrag.appendChild(renderTaskCard(item.task, item.cls));
    }
    $("list-todo").replaceChildren(todoFrag);
    $("empty-todo").hidden = todoItems.length > 0;

    $("count-waiting-others").textContent = String(waitingOthersItems.length);
    const waitingFrag = document.createDocumentFragment();
    for (const item of waitingOthersItems) {
      waitingFrag.appendChild(renderTaskCard(item.task, item.cls));
    }
    $("list-waiting-others").replaceChildren(waitingFrag);
    $("empty-waiting-others").hidden = waitingOthersItems.length > 0;

    closedTasks.sort((a, b) => {
      const aMs = parseTimestamp(a.closed_at ?? a.done_at ?? a.completed_at ?? a.updated_at ?? a.created_at) ?? 0;
      const bMs = parseTimestamp(b.closed_at ?? b.done_at ?? b.completed_at ?? b.updated_at ?? b.created_at) ?? 0;
      return bMs - aMs;
    });

    $("closedTasksCount").textContent = String(closedCount);
    const closedSection = $("closedTasksSection");
    closedSection.hidden = closedCount === 0;
    const visibleClosed = closedTasks.slice(0, state.closedVisibleCount);
    const closedFrag = document.createDocumentFragment();
    for (const task of visibleClosed) {
      closedFrag.appendChild(renderTaskCard(task, { section: "closed", waitingReason: "" }));
    }
    $("list-closed").replaceChildren(closedFrag);

    const remainingClosed = closedCount - visibleClosed.length;
    const moreWrap = $("closedMoreWrap");
    const moreBtn = $("closedMoreBtn");
    if (remainingClosed > 0) {
      const nextCount = Math.min(CLOSED_PAGE_SIZE, remainingClosed);
      moreBtn.textContent = `더 보기 (${remainingClosed}개 남음)`;
      moreBtn.setAttribute("aria-label", `끝난 할일 ${nextCount}개 더 보기 (전체 ${remainingClosed}개 남음)`);
      moreWrap.hidden = false;
    } else {
      moreWrap.hidden = true;
    }

    if (state.selectedTaskId && !$("taskDrawer").hidden) {
      const updated = findTaskById(state.selectedTaskId);
      if (updated) {
        renderDrawerData(updated, { preserveInputs: true });
      }
    }

    if (shouldRestoreScroll && prevScrollY !== null) {
      restorePageScrollTop(prevScrollY);
    }
    if (focusSnap) {
      restoreTaskFocusSnapshot(focusSnap);
    }
  }

  function renderDevices() {
    const count = state.devices.length;
    const max = state.maxDevices || MAX_DEVICES_FALLBACK;
    $("tabDevicesCount").textContent = `${count}/${max}`;
    $("deviceLimitPill").textContent = `${count} / ${max}`;

    const listEl = $("deviceList");
    const frag = document.createDocumentFragment();
    for (const dev of state.devices) {
      const li = el("li", "device-item");
      const name = String(dev.display_name ?? dev.computer_name ?? dev.name ?? dev.host_id ?? "장치");
      li.appendChild(el("span", "device-name", name));

      const metaParts = [];
      const statusLabel = labelForDeviceStatus(dev.status);
      const presenceLabel = labelForDeviceStatus(dev.presence);
      if (statusLabel) metaParts.push(statusLabel);
      if (presenceLabel && presenceLabel !== statusLabel) metaParts.push(presenceLabel);
      if (dev.last_seen_at) {
        const seenAtMs = parseTimestamp(dev.last_seen_at);
        const seenRel = seenAtMs !== null ? formatRelativeKo(seenAtMs) : formatDateTime(dev.last_seen_at);
        metaParts.push(`최근 확인 ${seenRel}`);
      } else if (dev.created_at) {
        metaParts.push(`등록 ${formatDueKo(dev.created_at) || formatDate(dev.created_at)}`);
      }
      const metaEl = el("span", "device-meta tabular-nums", metaParts.join(" · ") || "등록됨");
      const exactDevTs = dev.last_seen_at ? formatDateTime(dev.last_seen_at) : (dev.created_at ? formatDateTime(dev.created_at) : "");
      if (exactDevTs) metaEl.title = exactDevTs;
      li.appendChild(metaEl);
      frag.appendChild(li);
    }
    listEl.replaceChildren(frag);
    $("deviceListEmpty").hidden = count > 0;

    const atLimit = count >= max;
    $("addDeviceBtn").disabled = atLimit;
    $("deviceNameInput").disabled = atLimit;
    $("deviceLimitHint").hidden = !atLimit;
  }

  function updateRefreshStatus() {
    const statusEl = $("refreshStatus");
    if (!statusEl) return;
    if (!state.lastRefreshedAt) {
      statusEl.textContent = "30초마다 자동 새로고침";
      statusEl.removeAttribute("title");
      return;
    }
    const elapsed = formatElapsedKo(Math.max(0, Date.now() - state.lastRefreshedAt), "ms");
    const rel = elapsed === "방금" ? "방금 업데이트" : `${elapsed} 전 업데이트`;
    statusEl.textContent = `${rel} · 30초 자동 새로고침`;
    const exact = formatDateTime(state.lastRefreshedAt);
    if (exact) statusEl.title = exact;
  }

  function renderDrawerData(task, options = {}) {
    const preserveInputs = Boolean(options.preserveInputs);
    const id = taskIdOf(task);
    const groupKey = groupForStatus(task.status);
    const overdue = isTaskOverdue(task);

    const statusPill = $("drawerStatusPill");
    statusPill.className = `status-pill is-${groupKey}`;
    statusPill.textContent = labelForStatus(task.status);

    $("drawerOverdueBadge").hidden = !overdue;
    const drawerIdEl = $("drawerTaskId");
    drawerIdEl.textContent = shortTaskId(id);
    drawerIdEl.title = id;
    $("drawerTitle").textContent = String(task.title || "(제목 없음)");
    $("drawerProject").textContent = String(task.project_name || task.project_id || "-");
    $("drawerArea").textContent = String(task.area_name || task.area_id || "-");

    const dueEl = $("drawerDue");
    const dueVal = task.due_at ?? task.due_date;
    dueEl.textContent = dueVal ? (formatDueKo(dueVal) || formatDate(dueVal)) : "-";
    const exactDrawerDue = dueVal ? formatDateTime(dueVal) : "";
    if (exactDrawerDue) dueEl.title = exactDrawerDue;
    else dueEl.removeAttribute("title");
    dueEl.classList.toggle("is-overdue", overdue);

    $("drawerPriority").textContent = labelForPriority(task.priority) || "-";

    const blockedReason = getBlockedReason(task);
    const blockedSec = $("drawerBlockedReasonSection");
    if (groupKey === "blocked" && blockedReason) {
      $("drawerBlockedReasonText").textContent = blockedReason;
      blockedSec.hidden = false;
    } else {
      $("drawerBlockedReasonText").textContent = "";
      blockedSec.hidden = true;
    }

    const statusLower = String(task.status || "").toLowerCase();
    const isClosed = CLOSED_STATUSES.has(statusLower);

    const rfEl = $("drawerReturnFeedback");
    const rfNoteEl = $("drawerReturnFeedbackNote");
    const rfMetaEl = $("drawerReturnFeedbackMeta");
    const rf = (task.return_feedback && typeof task.return_feedback === "object") ? task.return_feedback : null;
    const rfNote = rf ? String(rf.note || "").trim() : "";
    if (rfEl && rfNoteEl && rfMetaEl) {
      if (statusLower === "running" && rfNote) {
        rfNoteEl.textContent = rfNote;
        const metaParts = [];
        const rfBy = String(rf.by || "").trim();
        if (rfBy) metaParts.push(rfBy);
        const rfAt = formatRelativeKo(rf.at);
        if (rfAt) metaParts.push(rfAt);
        rfMetaEl.textContent = metaParts.join(" · ");
        const exactRfAt = rf.at ? formatDateTime(rf.at) : "";
        if (exactRfAt) rfMetaEl.title = exactRfAt;
        else rfMetaEl.removeAttribute("title");
        rfMetaEl.hidden = metaParts.length === 0;
        rfEl.hidden = false;
      } else {
        rfNoteEl.textContent = "";
        rfMetaEl.textContent = "";
        rfMetaEl.hidden = true;
        rfEl.hidden = true;
      }
    }

    let notice = state.lastNoticeByTask.get(id) || "";
    if (isClosed || (notice === OWNER_CONFIRM_NOTICE && statusLower !== "verifying" && statusLower !== "verified")) {
      state.lastNoticeByTask.delete(id);
      notice = "";
    }
    showNotice("drawerNotice", notice);

    const desc = String(task.description || "").trim();
    $("drawerDescription").textContent = desc || "설명이 없습니다.";

    const checklist = parseAcceptanceCriteria(task);
    const clEl = $("drawerChecklist");
    const clFrag = document.createDocumentFragment();
    for (const item of checklist) {
      const li = el("li", "checklist-item");
      const mark = el("span", item.done ? "check-mark is-done" : "check-mark", item.done ? "✓" : "");
      mark.setAttribute("aria-hidden", "true");
      li.appendChild(mark);
      li.appendChild(el("span", "", item.text));
      clFrag.appendChild(li);
    }
    clEl.replaceChildren(clFrag);
    $("drawerChecklistEmpty").hidden = checklist.length > 0;

    const timeline = parseTimeline(task);
    const tlEl = $("drawerTimeline");
    const tlSig = JSON.stringify(timeline.map((e) => [e.kind, e.author, e.at || "", e.body]));
    if (tlEl.dataset.sig !== tlSig) {
      const tlFrag = document.createDocumentFragment();
      for (const entry of timeline) {
        const li = el("li", entry.kind === "audit" ? "timeline-item is-audit" : "timeline-item is-comment");
        const head = el("div", "timeline-head");
        head.appendChild(el("span", "timeline-author", entry.author));
        if (entry.at) {
          const timeEl = el("span", "timeline-time tabular-nums", formatRelativeKo(entry.at) || formatDateTime(entry.at));
          const exactEntryAt = formatDateTime(entry.at);
          if (exactEntryAt) timeEl.title = exactEntryAt;
          head.appendChild(timeEl);
        }
        li.appendChild(head);
        li.appendChild(el("p", "timeline-body", entry.body));
        tlFrag.appendChild(li);
      }
      tlEl.replaceChildren(tlFrag);
      tlEl.dataset.sig = tlSig;
    }
    $("drawerTimelineEmpty").hidden = timeline.length > 0;

    const assignedToAgent = isAssignedToAgent(task);
    const agentNoticeEl = $("drawerAgentAssignedNotice");
    const waitingReviewEl = $("drawerWaitingReviewNote");
    const primaryWrapEl = $("drawerPrimaryActionWrap");
    const primaryBtnEl = $("drawerPrimaryActionBtn");
    const secondaryWrapEl = $("drawerSecondaryActions");
    const blockToggleBtn = $("btnBlockToggle");
    const handToAgentBtn = $("btnHandToAgent");
    const actionsSectionEl = $("drawerActionsSection");

    if (assignedToAgent) {
      const agentName = getAgentDisplayName(task);
      const subject = withSubjectParticle(agentName);
      let agentMsg = `${subject} 맡았어요`;
      if (isClosed) {
        agentMsg = `${subject} 맡았던 할일이에요`;
      } else if (OWNER_REVIEW_STATUSES.has(statusLower)) {
        agentMsg = `${subject} 마치고 확인을 기다리고 있어요`;
      } else if (statusLower === "running") {
        agentMsg = `${subject} 하고 있어요`;
      } else if (statusLower === "blocked") {
        agentMsg = `${subject} 맡은 할일이 막혀 있어요`;
      } else if (AGENT_PRE_START_STATUSES.has(statusLower)) {
        agentMsg = `${subject} 맡았어요`;
      }
      agentNoticeEl.textContent = agentMsg;
      agentNoticeEl.hidden = false;
      waitingReviewEl.hidden = true;
      primaryWrapEl.hidden = true;
      secondaryWrapEl.hidden = true;
      blockToggleBtn.hidden = true;
      handToAgentBtn.hidden = true;
      state.primaryActionSpec = null;
      if (state.blockFormOpenFor === id) state.blockFormOpenFor = null;
      $("blockForm").hidden = true;
      blockToggleBtn.setAttribute("aria-expanded", "false");
      actionsSectionEl.hidden = false;
    } else if (isClosed) {
      agentNoticeEl.textContent = "";
      agentNoticeEl.hidden = true;
      waitingReviewEl.hidden = true;
      primaryWrapEl.hidden = true;
      secondaryWrapEl.hidden = true;
      blockToggleBtn.hidden = true;
      handToAgentBtn.hidden = true;
      state.primaryActionSpec = null;
      if (state.blockFormOpenFor === id) state.blockFormOpenFor = null;
      $("blockForm").hidden = true;
      blockToggleBtn.setAttribute("aria-expanded", "false");
      actionsSectionEl.hidden = true;
    } else if (OWNER_REVIEW_STATUSES.has(statusLower)) {
      agentNoticeEl.textContent = "";
      agentNoticeEl.hidden = true;
      waitingReviewEl.textContent = "대표가 보고 있어요";
      waitingReviewEl.hidden = false;
      primaryWrapEl.hidden = true;
      secondaryWrapEl.hidden = true;
      blockToggleBtn.hidden = true;
      handToAgentBtn.hidden = true;
      state.primaryActionSpec = null;
      if (state.blockFormOpenFor === id) state.blockFormOpenFor = null;
      $("blockForm").hidden = true;
      blockToggleBtn.setAttribute("aria-expanded", "false");
      actionsSectionEl.hidden = false;
    } else {
      agentNoticeEl.textContent = "";
      agentNoticeEl.hidden = true;
      waitingReviewEl.hidden = true;
      const spec = getPrimaryActionSpec(statusLower);
      state.primaryActionSpec = spec;
      if (spec) {
        primaryBtnEl.textContent = spec.label;
        primaryBtnEl.disabled = false;
        primaryWrapEl.hidden = false;
      } else {
        primaryWrapEl.hidden = true;
      }
      const canShowBlock = statusLower !== "blocked";
      const canShowHandToAgent = hasConnectedAgentDevice();
      blockToggleBtn.hidden = !canShowBlock;
      blockToggleBtn.disabled = false;
      handToAgentBtn.hidden = !canShowHandToAgent;
      handToAgentBtn.disabled = false;
      secondaryWrapEl.hidden = !(canShowBlock || canShowHandToAgent);
      actionsSectionEl.hidden = false;
      if (!canShowBlock) {
        if (state.blockFormOpenFor === id) state.blockFormOpenFor = null;
        $("blockForm").hidden = true;
        blockToggleBtn.setAttribute("aria-expanded", "false");
      }
    }

    if (!preserveInputs) {
      const blockOpen = !assignedToAgent && !isClosed && state.blockFormOpenFor === id;
      $("blockForm").hidden = !blockOpen;
      $("btnBlockToggle").setAttribute("aria-expanded", String(blockOpen));
      $("commentInput").value = state.commentDrafts.get(id) || "";
      $("blockReasonInput").value = state.blockDrafts.get(id) || "";
      showError("drawerActionError", "");
      showError("blockError", "");
      showError("commentError", "");
    }
  }

  async function fetchTaskDetail(id) {
    if (!id || state.signedOut) return;
    const reqSeq = (state.detailReqSeq += 1);
    state.detailLatestSeqByTask.set(id, reqSeq);
    const res = await apiFetch(`/api/me/tasks/${encodeURIComponent(id)}`).catch(() => null);
    if (!res) return;
    if (res.status === 401) {
      setSignedOut();
      return;
    }
    if (reqSeq < (state.detailLatestSeqByTask.get(id) || 0)) {
      return;
    }
    if (res.status === 403) {
      if (state.selectedTaskId === id && !$("taskDrawer").hidden) {
        showError("drawerActionError", errorTextFrom(res.data, "이 작업을 수행할 권한이 없습니다."));
      }
      await refreshTasks({ silent: true, includeDetail: false });
      return;
    }
    if (!res.ok || !res.data || typeof res.data !== "object") return;
    const baseTask = res.data.task && typeof res.data.task === "object" ? res.data.task : res.data;
    const mergedDetail = {
      ...baseTask,
      ...(Array.isArray(res.data.comments) ? { comments: res.data.comments } : {}),
      ...(Array.isArray(res.data.audit) ? { audit: res.data.audit } : {}),
      ...(Array.isArray(res.data.timeline) ? { timeline: res.data.timeline } : {}),
      ...(Array.isArray(res.data.evidence) ? { evidence: res.data.evidence } : {}),
      ...(res.data.actor_names && typeof res.data.actor_names === "object" ? { actor_names: res.data.actor_names } : {}),
    };
    state.taskDetails.set(id, mergedDetail);
    if (state.selectedTaskId === id && !$("taskDrawer").hidden) {
      const merged = findTaskById(id) || mergedDetail;
      renderDrawerData(merged, { preserveInputs: true });
    }
  }

  function openTaskDrawer(id, triggerEl) {
    const task = findTaskById(id);
    if (!task) return;
    state.lastFocusedBeforeDrawer = triggerEl || document.activeElement;
    state.lastFocusedTaskId = id;
    state.selectedTaskId = id;
    renderTasks();
    renderDrawerData(task, { preserveInputs: false });
    $("drawerBackdrop").hidden = false;
    $("taskDrawer").hidden = false;
    document.body.classList.add("drawer-open");
    $("drawerCloseBtn").focus();
    fetchTaskDetail(id);
  }

  function closeDrawer(options = {}) {
    $("drawerBackdrop").hidden = true;
    $("taskDrawer").hidden = true;
    document.body.classList.remove("drawer-open");
    const lastTaskId = state.lastFocusedTaskId;
    state.selectedTaskId = null;
    state.blockFormOpenFor = null;
    state.lastFocusedTaskId = null;
    const cards = document.querySelectorAll(".task-card.is-selected");
    cards.forEach((c) => c.classList.remove("is-selected"));
    if (!options.skipFocusRestore) {
      let restoreEl = state.lastFocusedBeforeDrawer;
      if (!isFocusableVisibleMe(restoreEl) && lastTaskId) {
        const panel = $("panelTasks");
        if (panel && !panel.hidden) {
          const fallback = panel.querySelector(`.task-card[data-task-id="${cssEscMe(lastTaskId)}"]`);
          if (isFocusableVisibleMe(fallback)) restoreEl = fallback;
        }
      }
      if (isFocusableVisibleMe(restoreEl)) {
        try {
          restoreEl.focus({ preventScroll: true });
        } catch {
          try { restoreEl.focus(); } catch {}
        }
      }
    }
  }

  async function refreshTasks({ silent = false, includeDetail = false } = {}) {
    if (state.refreshInFlight || state.signedOut) return;
    state.refreshInFlight = true;
    if (!silent) {
      showError("tasksError", "");
    }
    let openTaskIdToRefresh = null;
    try {
      const res = await apiFetch("/api/me/tasks");
      if (res.status === 401) {
        setSignedOut();
        return;
      }
      if (res.status === 403) {
        if (!state.loadedOnce) {
          clearSlowLoadHintTimer();
          $("loadingSkeleton").hidden = true;
        }
        showError("tasksError", errorTextFrom(res.data, "이 작업을 수행할 권한이 없습니다."));
        return;
      }
      if (!res.ok) {
        if (!state.loadedOnce) {
          clearSlowLoadHintTimer();
          $("loadingSkeleton").hidden = true;
        }
        if (res.status >= 500 && res.status < 600) {
          showDisconnectError("tasksError", { status: res.status, message: errorTextFrom(res.data, `HTTP ${res.status}`) });
        } else {
          showError("tasksError", errorTextFrom(res.data, "할일 목록을 불러오지 못했습니다."));
        }
        return;
      }
      setSignedIn();
      const payload = res.data;
      if (Array.isArray(payload)) {
        state.tasks = payload;
      } else if (payload && typeof payload === "object") {
        state.tasks = Array.isArray(payload.tasks) ? payload.tasks : [];
        if (payload.person || payload.display_name || payload.name) {
          applyProfile(payload);
        }
        if (Array.isArray(payload.devices)) {
          state.devices = payload.devices;
          renderDevices();
        }
      }
      clearSlowLoadHintTimer();
      state.loadedOnce = true;
      state.lastRefreshedAt = Date.now();
      showError("tasksError", "");
      renderTasks();
      updateRefreshStatus();
      if (includeDetail && state.selectedTaskId && !$("taskDrawer").hidden && !state.signedOut) {
        openTaskIdToRefresh = state.selectedTaskId;
      }
    } catch (err) {
      if (!state.loadedOnce) {
        clearSlowLoadHintTimer();
        $("loadingSkeleton").hidden = true;
      }
      showDisconnectError("tasksError", err);
    } finally {
      state.refreshInFlight = false;
    }
    if (openTaskIdToRefresh) {
      await fetchTaskDetail(openTaskIdToRefresh);
    }
  }

  async function refreshDevices() {
    if (state.signedOut) return;
    const res = await apiFetch("/api/me/devices").catch(() => null);
    if (!res) return;
    if (res.status === 401) {
      setSignedOut();
      return;
    }
    if (res.status === 403) {
      showError("deviceError", errorTextFrom(res.data, "이 작업을 수행할 권한이 없습니다."));
      await refreshTasks({ silent: true });
      return;
    }
    if (!res.ok || !res.data) return;
    if (Array.isArray(res.data)) {
      state.devices = res.data;
    } else if (Array.isArray(res.data.devices)) {
      state.devices = res.data.devices;
      if (Number.isFinite(Number(res.data.max_devices)) && Number(res.data.max_devices) > 0) {
        state.maxDevices = Number(res.data.max_devices);
      }
    }
    renderDevices();
    if (state.selectedTaskId && !$("taskDrawer").hidden) {
      const updated = findTaskById(state.selectedTaskId);
      if (updated) renderDrawerData(updated, { preserveInputs: true });
    }
  }

  async function loadInitial() {
    const statsGridEl = $("statsGrid");
    if (statsGridEl && !state.loadedOnce) statsGridEl.hidden = true;
    ensureSlowLoadHint();
    try {
      const meRes = await apiFetch("/api/me");
      if (meRes.status === 401) {
        setSignedOut();
        return;
      }
      if (meRes.status === 403) {
        showError("tasksError", errorTextFrom(meRes.data, "이 작업을 수행할 권한이 없습니다."));
        await refreshTasks({ silent: true });
        return;
      }
      if (meRes.ok && meRes.data) {
        setSignedIn();
        applyProfile(meRes.data);
        renderDevices();
      }
    } catch {
      // Fall through to /api/me/tasks to surface connection error cleanly.
    }
    await refreshTasks();
    if (!state.signedOut) {
      refreshDevices();
    }
  }

  async function updateTaskStatus(payload, successNotice) {
    const id = state.selectedTaskId;
    if (!id) return false;
    showError("drawerActionError", "");
    showError("blockError", "");

    const buttons = [$("drawerPrimaryActionBtn"), $("btnBlockToggle"), $("btnBlockSubmit"), $("btnHandToAgent")].filter(Boolean);
    buttons.forEach((b) => { b.disabled = true; });
    try {
      const res = await apiFetch(`/api/me/tasks/${encodeURIComponent(id)}/status`, {
        method: "POST",
        body: JSON.stringify(payload),
      });
      if (res.status === 401) {
        setSignedOut();
        return false;
      }
      if (res.status === 403) {
        const errId = payload.status === "blocked" ? "blockError" : "drawerActionError";
        showError(errId, errorTextFrom(res.data, "이 작업을 수행할 권한이 없습니다."));
        await refreshTasks({ silent: true });
        await fetchTaskDetail(id);
        return false;
      }
      if (!res.ok) {
        const errId = payload.status === "blocked" ? "blockError" : "drawerActionError";
        showError(errId, errorTextFrom(res.data, "상태를 바꾸지 못했습니다."));
        return false;
      }
      if (res.data && typeof res.data === "object") {
        const updatedTask = res.data.task && typeof res.data.task === "object" ? res.data.task : res.data;
        if (taskIdOf(updatedTask)) {
          const idx = state.tasks.findIndex((t) => taskIdOf(t) === id);
          if (idx >= 0) state.tasks[idx] = { ...state.tasks[idx], ...updatedTask };
          state.taskDetails.set(id, { ...(state.taskDetails.get(id) || {}), ...updatedTask });
        }
      }
      if (successNotice) {
        state.lastNoticeByTask.set(id, successNotice);
      }
      if (payload.status === "blocked") {
        state.blockDrafts.delete(id);
        state.blockFormOpenFor = null;
        $("blockReasonInput").value = "";
        $("blockForm").hidden = true;
        $("btnBlockToggle").setAttribute("aria-expanded", "false");
      }
      renderTasks();
      await refreshTasks({ silent: true });
      await fetchTaskDetail(id);
      return true;
    } catch (err) {
      const errId = payload.status === "blocked" ? "blockError" : "drawerActionError";
      showDisconnectError(errId, err);
      return false;
    } finally {
      buttons.forEach((b) => { b.disabled = false; });
      const current = findTaskById(id);
      if (current && state.selectedTaskId === id && !$("taskDrawer").hidden) {
        renderDrawerData(current, { preserveInputs: true });
      }
    }
  }

  async function handleHandToAgent() {
    const id = state.selectedTaskId;
    if (!id) return;
    const currentTask = findTaskById(id);
    if (currentTask && CLOSED_STATUSES.has(String(currentTask.status || "").toLowerCase())) {
      return;
    }
    showError("drawerActionError", "");
    if (!hasConnectedAgentDevice()) {
      showError("drawerActionError", "연결된 에이전트가 없습니다. '내 에이전트 연결' 탭에서 먼저 연결해 주세요.");
      return;
    }
    const btn = $("btnHandToAgent");
    btn.disabled = true;
    try {
      const res = await apiFetch(`/api/me/tasks/${encodeURIComponent(id)}/hand-to-my-agent`, {
        method: "POST",
        body: JSON.stringify({}),
      });
      if (res.status === 401) {
        setSignedOut();
        return;
      }
      if (res.status === 403) {
        showError("drawerActionError", errorTextFrom(res.data, "이 작업을 수행할 권한이 없습니다."));
        await refreshTasks({ silent: true });
        await fetchTaskDetail(id);
        return;
      }
      if (!res.ok) {
        showError("drawerActionError", errorTextFrom(res.data, "내 에이전트에게 넘기지 못했습니다."));
        return;
      }
      state.lastNoticeByTask.set(id, "내 에이전트에게 넘겼습니다.");
      showNotice("drawerNotice", "내 에이전트에게 넘겼습니다.");
      await refreshTasks({ silent: true });
      await fetchTaskDetail(id);
    } catch (err) {
      showDisconnectError("drawerActionError", err);
    } finally {
      const current = findTaskById(id);
      if (current && state.selectedTaskId === id && !$("taskDrawer").hidden) {
        renderDrawerData(current, { preserveInputs: true });
      } else {
        const closed = current ? CLOSED_STATUSES.has(String(current.status || "").toLowerCase()) : false;
        btn.hidden = closed || !hasConnectedAgentDevice();
        btn.disabled = btn.hidden;
      }
    }
  }

  async function handleCommentSubmit(ev) {
    ev.preventDefault();
    const id = state.selectedTaskId;
    if (!id) return;
    showError("commentError", "");
    const input = $("commentInput");
    const body = input.value.trim();
    if (!body) {
      showError("commentError", "댓글 내용을 입력해 주세요.");
      input.focus();
      return;
    }
    const btn = $("commentSubmitBtn");
    btn.disabled = true;
    try {
      const res = await apiFetch(`/api/me/tasks/${encodeURIComponent(id)}/comments`, {
        method: "POST",
        body: JSON.stringify({ body }),
      });
      if (res.status === 401) {
        setSignedOut();
        return;
      }
      if (res.status === 403) {
        showError("commentError", errorTextFrom(res.data, "이 작업을 수행할 권한이 없습니다."));
        await refreshTasks({ silent: true });
        await fetchTaskDetail(id);
        return;
      }
      if (!res.ok) {
        showError("commentError", errorTextFrom(res.data, "댓글을 등록하지 못했습니다."));
        return;
      }
      input.value = "";
      state.commentDrafts.delete(id);
      if (res.data && typeof res.data === "object") {
        const current = state.taskDetails.get(id) || findTaskById(id) || {};
        const prevComments = Array.isArray(current.comments) ? current.comments : [];
        const newComment = res.data.comment || {
          author: state.profile?.displayName || "나",
          body,
          created_at: Date.now(),
        };
        state.taskDetails.set(id, { ...current, comments: [...prevComments, newComment] });
      }
      const updated = findTaskById(id);
      if (updated) renderDrawerData(updated, { preserveInputs: true });
      await fetchTaskDetail(id);
    } catch (err) {
      showDisconnectError("commentError", err);
    } finally {
      btn.disabled = false;
    }
  }

  async function handleDeviceSubmit(ev) {
    ev.preventDefault();
    showError("deviceError", "");
    const input = $("deviceNameInput");
    const computerName = input.value.trim();
    if (!computerName) {
      showError("deviceError", "컴퓨터 이름을 입력해 주세요.");
      input.focus();
      return;
    }
    if (computerName.length > 80) {
      showError("deviceError", "컴퓨터 이름은 80자 이내로 입력해 주세요.");
      input.focus();
      return;
    }
    const max = state.maxDevices || MAX_DEVICES_FALLBACK;
    if (state.devices.length >= max) {
      showError("deviceError", `최대 ${max}대까지 연결할 수 있습니다.`);
      return;
    }

    const btn = $("addDeviceBtn");
    btn.disabled = true;
    try {
      const res = await apiFetch("/api/me/devices", {
        method: "POST",
        body: JSON.stringify({ computer_name: computerName }),
      });
      if (res.status === 401) {
        setSignedOut();
        return;
      }
      if (res.status === 403) {
        showError("deviceError", errorTextFrom(res.data, "이 작업을 수행할 권한이 없습니다."));
        await refreshTasks({ silent: true });
        return;
      }
      if (!res.ok) {
        showError("deviceError", errorTextFrom(res.data, "연결 설정을 발급하지 못했습니다."));
        return;
      }
      const data = res.data || {};
      const snippet = data.mcp_config !== undefined ? data.mcp_config : data;
      $("mcpConfigOutput").textContent = JSON.stringify(snippet, null, 2);
      $("mcpResultBox").hidden = false;
      $("copyMcpStatus").textContent = "";
      input.value = "";
      if (Array.isArray(data.devices)) {
        state.devices = data.devices;
      } else {
        state.devices = [
          ...state.devices,
          {
            display_name: data.display_name || computerName,
            host_id: data.host_id || "",
            status: "active",
            created_at: Date.now(),
          },
        ];
      }
      renderDevices();
      refreshDevices();
    } catch (err) {
      showDisconnectError("deviceError", err);
    } finally {
      btn.disabled = state.devices.length >= (state.maxDevices || MAX_DEVICES_FALLBACK);
    }
  }

  async function handleLogout() {
    showError("topbarError", "");
    const btn = $("logoutBtn");
    btn.disabled = true;
    try {
      const res = await apiFetch("/api/me/logout", { method: "POST" });
      if (!res.ok && res.status !== 401) {
        showError("topbarError", errorTextFrom(res.data, "로그아웃에 실패했습니다."));
        return;
      }
      setSignedOut("로그아웃되었습니다. 다시 보려면 초대 링크로 접속해 주세요.");
    } catch (err) {
      showDisconnectError("topbarError", err);
    } finally {
      btn.disabled = false;
    }
  }

  function bindEvents() {
    $("tabTasks").addEventListener("click", () => switchTab("tasks"));
    $("tabDevices").addEventListener("click", () => switchTab("devices"));
    $("emptyConnectAgentBtn").addEventListener("click", () => {
      switchTab("devices");
      $("deviceNameInput").focus();
    });

    $("refreshBtn").addEventListener("click", () => refreshTasks({ includeDetail: true }));
    $("logoutBtn").addEventListener("click", handleLogout);
    $("closedMoreBtn").addEventListener("click", () => {
      state.closedVisibleCount += CLOSED_PAGE_SIZE;
      renderTasks();
    });

    document.querySelectorAll(".stat-card[data-scroll-target]").forEach((btn) => {
      btn.addEventListener("click", () => {
        const target = $(btn.dataset.scrollTarget);
        if (target && !target.hidden) {
          if (target.tagName === "DETAILS") target.open = true;
          target.scrollIntoView({ behavior: "auto", block: "start" });
        }
      });
    });

    $("drawerBackdrop").addEventListener("click", () => closeDrawer());
    $("drawerCloseBtn").addEventListener("click", () => closeDrawer());

    document.addEventListener("keydown", (ev) => {
      if (isImeComposing(ev)) return;
      const drawer = $("taskDrawer");
      if (!drawer || drawer.hidden) return;
      if (ev.key === "Escape") {
        closeDrawer();
        return;
      }
      if (ev.key === "Tab") {
        const focusables = Array.from(
          drawer.querySelectorAll('a[href], button, input, textarea, select, [tabindex]:not([tabindex="-1"])')
        ).filter((node) => isFocusableVisibleMe(node));
        if (focusables.length === 0) return;
        const first = focusables[0];
        const last = focusables[focusables.length - 1];
        if (ev.shiftKey && (document.activeElement === first || !drawer.contains(document.activeElement))) {
          ev.preventDefault();
          last.focus();
        } else if (!ev.shiftKey && (document.activeElement === last || !drawer.contains(document.activeElement))) {
          ev.preventDefault();
          first.focus();
        }
      }
    });

    const guardImeEnterSubmit = (ev) => {
      if (ev.key === "Enter" && isImeComposing(ev)) {
        ev.preventDefault();
      }
    };
    $("blockReasonInput").addEventListener("keydown", guardImeEnterSubmit);
    $("deviceNameInput").addEventListener("keydown", guardImeEnterSubmit);

    $("drawerPrimaryActionBtn").addEventListener("click", () => {
      const spec = state.primaryActionSpec;
      if (!spec) return;
      updateTaskStatus(spec.payload, spec.notice);
    });

    $("btnBlockToggle").addEventListener("click", () => {
      const id = state.selectedTaskId;
      if (!id) return;
      const currentTask = findTaskById(id);
      if (currentTask && CLOSED_STATUSES.has(String(currentTask.status || "").toLowerCase())) {
        return;
      }
      const form = $("blockForm");
      const openNow = form.hidden;
      form.hidden = !openNow;
      state.blockFormOpenFor = openNow ? id : null;
      $("btnBlockToggle").setAttribute("aria-expanded", String(openNow));
      showError("blockError", "");
      if (openNow) {
        $("blockReasonInput").value = state.blockDrafts.get(id) || "";
        $("blockReasonInput").focus();
      }
    });

    $("btnBlockCancel").addEventListener("click", () => {
      state.blockFormOpenFor = null;
      $("blockForm").hidden = true;
      $("btnBlockToggle").setAttribute("aria-expanded", "false");
      showError("blockError", "");
    });

    $("blockReasonInput").addEventListener("input", () => {
      if (state.selectedTaskId) {
        state.blockDrafts.set(state.selectedTaskId, $("blockReasonInput").value);
      }
      showError("blockError", "");
    });

    $("blockForm").addEventListener("submit", async (ev) => {
      ev.preventDefault();
      const id = state.selectedTaskId;
      const currentTask = id ? findTaskById(id) : null;
      if (currentTask && CLOSED_STATUSES.has(String(currentTask.status || "").toLowerCase())) {
        return;
      }
      const reason = $("blockReasonInput").value.trim();
      if (!reason) {
        showError("blockError", "막힌 이유를 한 줄로 입력해 주세요.");
        $("blockReasonInput").focus();
        return;
      }
      await updateTaskStatus({ status: "blocked", reason }, "막힘 상태로 등록했습니다.");
    });

    $("btnHandToAgent").addEventListener("click", handleHandToAgent);

    $("commentInput").addEventListener("input", () => {
      if (state.selectedTaskId) {
        state.commentDrafts.set(state.selectedTaskId, $("commentInput").value);
      }
      showError("commentError", "");
    });

    $("commentForm").addEventListener("submit", handleCommentSubmit);
    $("deviceForm").addEventListener("submit", handleDeviceSubmit);

    $("copyMcpBtn").addEventListener("click", async () => {
      const text = $("mcpConfigOutput").textContent || "";
      if (!text) return;
      try {
        await navigator.clipboard.writeText(text);
        $("copyMcpStatus").textContent = "복사되었습니다.";
      } catch {
        $("copyMcpStatus").textContent = "직접 선택해서 복사해 주세요.";
      }
    });

    document.addEventListener("visibilitychange", () => {
      if (
        document.visibilityState === "visible" &&
        !state.signedOut &&
        Date.now() - state.lastRefreshedAt >= POLL_INTERVAL_MS
      ) {
        refreshTasks({ silent: true, includeDetail: true });
      }
    });
  }

  function startPolling() {
    if (state.pollTimerId !== null) return;
    state.pollTimerId = window.setInterval(() => {
      if (document.visibilityState === "visible" && !state.signedOut) {
        refreshTasks({ silent: true, includeDetail: true });
      }
    }, POLL_INTERVAL_MS);
  }

  bindEvents();
  updateRefreshStatus();
  loadInitial().then(startPolling);
})();
