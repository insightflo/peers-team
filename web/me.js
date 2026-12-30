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
    completeDrafts: new Map(),
    completeChecks: new Map(),
    completePostedNoteByTask: new Map(),
    completeFormOpenFor: null,
    completeSubmitInFlight: false,
    heroActionInFlight: false,
    heroActionError: "",
    heroActionErrorTaskId: "",
    accountMenuOpen: false,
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
    awayReadIds: new Set(),
    awayNewlyUnblockedIds: new Set(),
    awayLoadedForKey: "",
    awayUnreadCount: 0,
    pairTimerId: null,
    pairExpiresMs: 0,
    pairCode: "",
    pairUrl: "",
    pairBusy: false,
    pushConfigLoaded: false,
    pushServerEnabled: false,
    pushPublicKey: "",
    pushSupported: false,
    pushSubscribed: false,
    pushBusy: false,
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

  function isUrgentPriority(priority) {
    const norm = String(priority || "").trim().toLowerCase();
    return norm === "p0" || norm === "긴급" || norm === "urgent";
  }

  function shouldShowPriorityBadge(priority) {
    return isUrgentPriority(priority);
  }

  function setFieldError(inputId, errorId, msg) {
    const input = $(inputId);
    const errNode = $(errorId);
    if (!msg) {
      if (errNode) {
        errNode.replaceChildren();
        errNode.hidden = true;
      }
      if (input) {
        input.removeAttribute("aria-invalid");
        if (input.getAttribute("aria-describedby") === errorId) {
          input.removeAttribute("aria-describedby");
        }
      }
      return;
    }
    if (errNode) {
      errNode.textContent = String(msg);
      errNode.hidden = false;
    }
    if (input) {
      input.setAttribute("aria-invalid", "true");
      input.setAttribute("aria-describedby", errorId);
    }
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

  function compareTodoUrgency(a, b) {
    const ta = a.task;
    const tb = b.task;
    const aOverdue = isTaskOverdue(ta) ? 0 : 1;
    const bOverdue = isTaskOverdue(tb) ? 0 : 1;
    if (aOverdue !== bOverdue) return aOverdue - bOverdue;

    const aStatus = String(ta?.status || "").trim().toLowerCase();
    const bStatus = String(tb?.status || "").trim().toLowerCase();
    const aRunning = aStatus === "running" ? 0 : 1;
    const bRunning = bStatus === "running" ? 0 : 1;
    if (aRunning !== bRunning) return aRunning - bRunning;

    const aBlocked = aStatus === "blocked" ? 1 : 0;
    const bBlocked = bStatus === "blocked" ? 1 : 0;
    if (aBlocked !== bBlocked) return aBlocked - bBlocked;

    const aDue = parseTimestamp(ta?.due_at ?? ta?.due_date);
    const bDue = parseTimestamp(tb?.due_at ?? tb?.due_date);
    if (aDue !== null && bDue !== null && aDue !== bDue) return aDue - bDue;
    if (aDue !== null && bDue === null) return -1;
    if (aDue === null && bDue !== null) return 1;

    return 0;
  }

  function formatHeroDuePhrase(dueKo) {
    if (!dueKo) return "";
    if (dueKo === "어제 마감" || dueKo.endsWith("남음") || dueKo.endsWith("지남")) return dueKo;
    return `${dueKo} 마감`;
  }

  function getHeroWhyReason(task) {
    const statusLower = String(task?.status || "").trim().toLowerCase();
    const overdue = isTaskOverdue(task);
    const dueVal = task?.due_at ?? task?.due_date;
    const dueKo = dueVal ? formatDueKo(dueVal) : "";

    if (overdue) {
      let text = dueKo === "오늘" ? "오늘 마감 · 기한 지남" : (dueKo || "기한 지남");
      if (statusLower === "running") text += " · 하는 중";
      else if (statusLower === "blocked") text += " · 막힘";
      return { text, tone: "overdue" };
    }
    if (statusLower === "running") {
      const duePart = formatHeroDuePhrase(dueKo);
      return { text: duePart ? `하는 중 · ${duePart}` : "하는 중", tone: "running" };
    }
    if (statusLower === "blocked") {
      const duePart = formatHeroDuePhrase(dueKo);
      return { text: duePart ? `막힘 · ${duePart}` : "막혀 있어요", tone: "overdue" };
    }
    if (dueKo) {
      return { text: formatHeroDuePhrase(dueKo), tone: "normal" };
    }
    if (isAssignedToAgent(task)) {
      return { text: `${withSubjectParticle(getAgentDisplayName(task))} 맡았어요`, tone: "normal" };
    }
    return { text: "지금 시작할 수 있어요", tone: "normal" };
  }

  function getCompactRowCue(task) {
    const statusLower = String(task?.status || "").trim().toLowerCase();
    const overdue = isTaskOverdue(task);
    const dueVal = task?.due_at ?? task?.due_date;
    const dueKo = dueVal ? formatDueKo(dueVal) : "";
    if (overdue) return { text: dueKo === "오늘" ? "기한 지남" : (dueKo || "기한 지남"), tone: "overdue" };
    if (statusLower === "running") return { text: "하는 중", tone: "running" };
    if (statusLower === "blocked") return { text: "막힘", tone: "blocked" };
    if (dueKo) return { text: dueKo, tone: "normal" };
    if (isAssignedToAgent(task)) return { text: "에이전트", tone: "normal" };
    return { text: "시작 전", tone: "normal" };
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
        opensCompleteSheet: true,
      };
    }
    if (statusLower === "blocked") {
      return {
        label: "다시 시작하기",
        payload: { status: "running" },
        notice: "다시 시작했습니다.",
        opensCompleteSheet: false,
      };
    }
    return {
      label: "시작하기",
      payload: { status: "running" },
      notice: "할일을 시작했습니다.",
      opensCompleteSheet: false,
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

  function getAccountMenuItems() {
    const menu = $("accountMenu");
    if (!menu) return [];
    return Array.from(menu.querySelectorAll('[role="menuitem"]')).filter((node) => !node.disabled && !node.hidden);
  }

  function setAccountMenuOpen(open, options = {}) {
    const menu = $("accountMenu");
    const trigger = $("accountMenuBtn");
    if (!menu || !trigger) return;
    const nextOpen = Boolean(open) && !state.signedOut;
    state.accountMenuOpen = nextOpen;
    menu.hidden = !nextOpen;
    trigger.setAttribute("aria-expanded", String(nextOpen));
    if (nextOpen) {
      updateRefreshStatus();
      const items = getAccountMenuItems();
      if (items.length > 0 && options.focusItem) {
        const target = options.focusItem === "last" ? items[items.length - 1] : items[0];
        target.focus();
      }
    } else if (options.restoreFocus && isFocusableVisibleMe(trigger)) {
      trigger.focus();
    }
  }

  function setSignedOut(message) {
    clearSlowLoadHintTimer();
    state.signedOut = true;
    setAccountMenuOpen(false);
    closePairDeviceDialog();
    closeDrawer({ skipFocusRestore: true });
    $("workspaceView").hidden = true;
    $("authView").hidden = false;
    $("authMessage").textContent =
      message || "초대 링크로 다시 접속하거나 대표에게 새 초대 링크를 요청해 주세요.";
    $("greetingHeading").textContent = "내 할일";
    $("summaryLine").textContent = "로그인이 필요합니다";
    $("refreshStatus").textContent = "";
    const wrap = $("accountMenuWrap");
    if (wrap) wrap.hidden = true;
  }

  function setSignedIn() {
    state.signedOut = false;
    $("workspaceView").hidden = false;
    $("authView").hidden = true;
    const wrap = $("accountMenuWrap");
    if (wrap) wrap.hidden = false;
  }

  function switchTab(tab) {
    state.activeTab = tab === "devices" ? "devices" : "tasks";
    const isTasks = state.activeTab === "tasks";
    $("tabTasks").setAttribute("aria-selected", String(isTasks));
    $("tabDevices").setAttribute("aria-selected", String(!isTasks));
    $("panelTasks").hidden = !isTasks;
    $("panelDevices").hidden = isTasks;
  }

  function getAwayStorageSuffix() {
    const pid = String(state.profile?.personId || "").trim();
    return pid ? `.${pid}` : "";
  }

  function getAwayKeys() {
    const suf = getAwayStorageSuffix();
    return {
      lastSeen: suf ? `pt.me.lastSeenAt${suf}` : "pt.me.lastSeenAt",
      readIds: `pt.me.awayRead${suf}`,
      blockedDeps: `pt.me.blockedDeps${suf}`,
      unblockedIds: `pt.me.newlyUnblocked${suf}`,
    };
  }

  function safeLsGet(key) {
    try {
      return window.localStorage.getItem(key);
    } catch {
      return null;
    }
  }

  function safeLsSet(key, value) {
    try {
      window.localStorage.setItem(key, String(value));
    } catch {
      // Ignore storage errors (private mode / quota).
    }
  }

  function safeLsRemove(key) {
    try {
      window.localStorage.removeItem(key);
    } catch {
      // Ignore storage errors.
    }
  }

  function readJsonArraySet(key) {
    const raw = safeLsGet(key);
    if (!raw) return new Set();
    try {
      const parsed = JSON.parse(raw);
      return Array.isArray(parsed) ? new Set(parsed.map((x) => String(x || "")).filter(Boolean)) : new Set();
    } catch {
      return new Set();
    }
  }

  function writeJsonSet(key, setObj) {
    safeLsSet(key, JSON.stringify(Array.from(setObj)));
  }

  function ensureAwayStateLoaded() {
    const keys = getAwayKeys();
    if (state.awayLoadedForKey === keys.lastSeen) return;
    state.awayLoadedForKey = keys.lastSeen;
    state.awayReadIds = readJsonArraySet(keys.readIds);
    state.awayNewlyUnblockedIds = readJsonArraySet(keys.unblockedIds);
  }

  function getOrInitMeLastSeenAt() {
    const keys = getAwayKeys();
    ensureAwayStateLoaded();
    let lastSeen = parseTimestamp(safeLsGet(keys.lastSeen));
    if (lastSeen === null || lastSeen <= 0) {
      const legacy = keys.lastSeen !== "pt.me.lastSeenAt" ? parseTimestamp(safeLsGet("pt.me.lastSeenAt")) : null;
      if (legacy !== null && legacy > 0) {
        lastSeen = legacy;
        safeLsSet(keys.lastSeen, String(lastSeen));
      } else {
        lastSeen = Date.now();
        safeLsSet(keys.lastSeen, String(lastSeen));
      }
    }
    return lastSeen;
  }

  function syncDocumentTitle() {
    const unread = Number(state.awayUnreadCount || 0);
    document.title = unread > 0 ? `(${unread}) 내 할일 — peers-team` : "내 할일 — peers-team";
  }

  function updateBlockedDepsSnapshot(taskMap) {
    const keys = getAwayKeys();
    ensureAwayStateLoaded();
    const prevBlocked = readJsonArraySet(keys.blockedDeps);
    const curBlocked = new Set();
    let unblockedChanged = false;

    for (const task of state.tasks) {
      const id = taskIdOf(task);
      if (!id) continue;
      const st = String(task.status || "queued").trim().toLowerCase();
      if (CLOSED_STATUSES.has(st)) continue;
      const depInfo = getUnresolvedDependencyInfo(task, taskMap);
      if (depInfo) {
        curBlocked.add(id);
      } else if (prevBlocked.has(id) && !state.awayReadIds.has(id)) {
        state.awayNewlyUnblockedIds.add(id);
        unblockedChanged = true;
      }
    }
    writeJsonSet(keys.blockedDeps, curBlocked);
    if (unblockedChanged) {
      writeJsonSet(keys.unblockedIds, state.awayNewlyUnblockedIds);
    }
  }

  function hasDependencyClosedSince(task, taskMap, sinceMs) {
    const deps = parseDependsOn(task);
    if (!deps.length) return false;
    if (getUnresolvedDependencyInfo(task, taskMap)) return false;
    for (const dep of deps) {
      if (dep && typeof dep === "object") {
        const dst = String(dep.status || "").trim().toLowerCase();
        const dTs = parseTimestamp(dep.closed_at ?? dep.done_at ?? dep.completed_at ?? dep.updated_at);
        if (CLOSED_STATUSES.has(dst) && dTs !== null && dTs > sinceMs) return true;
      } else {
        const depStr = String(dep || "").trim();
        if (depStr && taskMap && taskMap.has(depStr)) {
          const dt = taskMap.get(depStr);
          const dst = String(dt?.status || "").trim().toLowerCase();
          const dTs = parseTimestamp(dt?.closed_at ?? dt?.done_at ?? dt?.completed_at ?? dt?.updated_at);
          if (CLOSED_STATUSES.has(dst) && dTs !== null && dTs > sinceMs) return true;
        }
      }
    }
    return false;
  }

  function collectAwayChanges(taskMap) {
    if (!state.loadedOnce || state.signedOut) return [];
    const lastSeenAt = getOrInitMeLastSeenAt();
    ensureAwayStateLoaded();
    const items = [];
    const seenTaskIds = new Set();

    for (const rawTask of state.tasks) {
      const id = taskIdOf(rawTask);
      if (!id || seenTaskIds.has(id) || state.awayReadIds.has(id)) continue;
      const task = mergeTaskData(rawTask);
      const st = String(task.status || "queued").trim().toLowerCase();
      if (CLOSED_STATUSES.has(st)) continue;

      let reason = "";
      let atMs = 0;

      // Priority 1: returned task (return_feedback)
      const rf = task.return_feedback && typeof task.return_feedback === "object" ? task.return_feedback : null;
      const rfNote = rf ? String(rf.note || "").trim() : "";
      const rfAt = rf ? parseTimestamp(rf.at) : null;
      const rfEffectiveAt = rfAt !== null ? rfAt : parseTimestamp(task.updated_at);
      if (rfNote && rfEffectiveAt !== null && rfEffectiveAt > lastSeenAt) {
        reason = "돌려보내짐";
        atMs = rfEffectiveAt;
      }

      // Priority 2: owner comments since lastSeenAt
      if (!reason) {
        const comments = Array.isArray(task.comments) ? task.comments : [];
        let latestOwnerAt = null;
        for (const c of comments) {
          if (!c || typeof c !== "object") continue;
          const actorRaw = String(c.actor ?? c.author ?? c.created_by ?? "").trim();
          const actorName = String(c.author_name ?? c.actor_name ?? "").trim();
          const isOwner = isOwnerActorToken(actorRaw) || isOwnerActorToken(actorName);
          if (!isOwner) continue;
          const cAt = parseTimestamp(c.created_at ?? c.at ?? c.timestamp);
          if (cAt !== null && cAt > lastSeenAt && (latestOwnerAt === null || cAt > latestOwnerAt)) {
            latestOwnerAt = cAt;
          }
        }
        const metaOwnerAt = parseTimestamp(task.last_owner_comment_at);
        if (metaOwnerAt !== null && metaOwnerAt > lastSeenAt && (latestOwnerAt === null || metaOwnerAt > latestOwnerAt)) {
          latestOwnerAt = metaOwnerAt;
        }
        if (latestOwnerAt !== null) {
          reason = "대표 댓글";
          atMs = latestOwnerAt;
        }
      }

      // Priority 3: newly unblocked (depends_on resolved)
      if (!reason && (state.awayNewlyUnblockedIds.has(id) || hasDependencyClosedSince(task, taskMap, lastSeenAt))) {
        reason = "앞선 일 끝남";
        atMs = parseTimestamp(task.updated_at) || lastSeenAt + 1;
      }

      // Priority 4: newly assigned task
      if (!reason) {
        const assignedAt = parseTimestamp(task.assigned_at ?? task.human_assigned_at ?? task.created_at);
        let auditAssignedAt = null;
        const auditList = Array.isArray(task.audit) ? task.audit : [];
        for (const a of auditList) {
          if (!a || typeof a !== "object") continue;
          const ev = String(a.event || "").trim().toLowerCase();
          if (ev === "assigned" || ev === "human_assigned" || ev === "created" || ev === "task_created") {
            const aAt = parseTimestamp(a.created_at ?? a.at ?? a.timestamp);
            if (aAt !== null && aAt > lastSeenAt && (auditAssignedAt === null || aAt > auditAssignedAt)) {
              auditAssignedAt = aAt;
            }
          }
        }
        const hitAt = (auditAssignedAt !== null && (assignedAt === null || auditAssignedAt > assignedAt))
          ? auditAssignedAt
          : ((assignedAt !== null && assignedAt > lastSeenAt) ? assignedAt : null);
        if (hitAt !== null) {
          reason = "새로 맡김";
          atMs = hitAt;
        }
      }

      if (reason) {
        seenTaskIds.add(id);
        items.push({
          taskId: id,
          title: String(task.title || "(제목 없음)"),
          reason,
          atMs,
        });
      }
    }

    items.sort((a, b) => b.atMs - a.atMs);
    return items;
  }

  function markAwayTaskRead(taskId) {
    const id = String(taskId || "").trim();
    if (!id) return;
    const keys = getAwayKeys();
    ensureAwayStateLoaded();
    state.awayReadIds.add(id);
    writeJsonSet(keys.readIds, state.awayReadIds);
    if (state.awayNewlyUnblockedIds.has(id)) {
      state.awayNewlyUnblockedIds.delete(id);
      writeJsonSet(keys.unblockedIds, state.awayNewlyUnblockedIds);
    }
  }

  function dismissAllAwayChanges() {
    const keys = getAwayKeys();
    const nowMs = Date.now();
    safeLsSet(keys.lastSeen, String(nowMs));
    state.awayReadIds = new Set();
    state.awayNewlyUnblockedIds = new Set();
    safeLsRemove(keys.readIds);
    safeLsRemove(keys.unblockedIds);
    renderTasks();
  }

  function renderAwayChangesStrip(taskMap) {
    const panelTasks = $("panelTasks");
    if (!panelTasks) return;
    let strip = $("awayChangesStrip");
    if (!strip) {
      strip = el("section", "panel-card");
      strip.id = "awayChangesStrip";
      strip.setAttribute("aria-label", "없는 동안 바뀐 것");
      strip.style.marginBottom = "12px";
      strip.style.padding = "10px 12px";
      const anchor = $("tasksOverviewHead") || $("heroTaskSlot") || panelTasks.firstChild;
      if (anchor) panelTasks.insertBefore(strip, anchor);
      else panelTasks.appendChild(strip);
    }

    const items = collectAwayChanges(taskMap);
    state.awayUnreadCount = items.length;
    syncDocumentTitle();

    if (items.length === 0) {
      strip.replaceChildren();
      strip.hidden = true;
      return;
    }

    const head = el("div", "");
    head.style.display = "flex";
    head.style.alignItems = "center";
    head.style.justifyContent = "space-between";
    head.style.gap = "8px";
    head.style.marginBottom = "6px";
    head.style.flexWrap = "wrap";

    const titleWrap = el("div", "");
    titleWrap.style.display = "flex";
    titleWrap.style.alignItems = "center";
    titleWrap.style.gap = "6px";
    const heading = el("strong", "", "없는 동안 바뀐 것");
    heading.style.fontSize = "13px";
    titleWrap.appendChild(heading);
    const cnt = el("span", "count-badge tabular-nums", String(items.length));
    titleWrap.appendChild(cnt);
    head.appendChild(titleWrap);

    const dismissBtn = el("button", "btn btn-secondary", "모두 확인");
    dismissBtn.type = "button";
    dismissBtn.style.minHeight = "30px";
    dismissBtn.style.padding = "0 10px";
    dismissBtn.style.fontSize = "12px";
    dismissBtn.addEventListener("click", dismissAllAwayChanges);
    head.appendChild(dismissBtn);

    const list = el("ul", "");
    list.style.listStyle = "none";
    list.style.margin = "0";
    list.style.padding = "0";
    list.style.display = "flex";
    list.style.flexDirection = "column";
    list.style.gap = "4px";

    for (const item of items) {
      const li = el("li", "");
      const rowBtn = el("button", "task-row-compact");
      rowBtn.type = "button";
      rowBtn.dataset.awayTaskId = item.taskId;
      rowBtn.style.width = "100%";
      rowBtn.style.textAlign = "left";
      rowBtn.style.minHeight = "36px";
      rowBtn.style.padding = "6px 8px";
      rowBtn.style.display = "flex";
      rowBtn.style.alignItems = "center";
      rowBtn.style.gap = "8px";

      const tag = el("span", "task-meta-chip", item.reason);
      tag.style.flexShrink = "0";
      rowBtn.appendChild(tag);

      const titleSpan = el("span", "task-row-title", item.title);
      titleSpan.style.flex = "1";
      titleSpan.style.minWidth = "0";
      titleSpan.style.overflow = "hidden";
      titleSpan.style.textOverflow = "ellipsis";
      titleSpan.style.whiteSpace = "nowrap";
      rowBtn.appendChild(titleSpan);

      if (item.atMs > 0) {
        const timeSpan = el("span", "task-row-cue tabular-nums", formatRelativeKo(item.atMs));
        timeSpan.style.flexShrink = "0";
        rowBtn.appendChild(timeSpan);
      }

      rowBtn.addEventListener("click", () => {
        markAwayTaskRead(item.taskId);
        openTaskDrawer(item.taskId, rowBtn);
      });
      li.appendChild(rowBtn);
      list.appendChild(li);
    }

    strip.replaceChildren(head, list);
    strip.hidden = false;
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
    $("greetingHeading").textContent = "내 할일";
    const menuNameEl = $("accountMenuName");
    if (menuNameEl) menuNameEl.textContent = state.profile.displayName;
    const menuBtnEl = $("accountMenuBtn");
    if (menuBtnEl) menuBtnEl.setAttribute("aria-label", `${state.profile.displayName} 계정 메뉴`);
    syncDocumentTitle();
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
    if (shouldShowPriorityBadge(task.priority)) {
      top.appendChild(el("span", "task-meta-chip", labelForPriority(task.priority)));
    }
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

  function renderCompactTodoRow(task) {
    const id = taskIdOf(task);
    const groupKey = groupForStatus(task.status);
    const overdue = isTaskOverdue(task);
    const row = el("button", "task-row-compact");
    row.type = "button";
    row.dataset.taskId = id;
    if (state.selectedTaskId === id) {
      row.classList.add("is-selected");
    }

    const dotClass = overdue ? "row-status-dot is-overdue" : `row-status-dot is-${groupKey}`;
    const dot = el("span", dotClass);
    dot.setAttribute("aria-hidden", "true");
    row.appendChild(dot);

    if (shouldShowPriorityBadge(task.priority)) {
      row.appendChild(el("span", "row-urgent-tag", labelForPriority(task.priority)));
    }

    row.appendChild(el("span", "task-row-title", String(task.title || "(제목 없음)")));

    const cue = getCompactRowCue(task);
    const cueEl = el("span", cue.tone === "normal" ? "task-row-cue" : `task-row-cue is-${cue.tone}`, cue.text);
    const dueVal = task.due_at ?? task.due_date;
    if (dueVal) {
      const exactDue = formatDateTime(dueVal);
      if (exactDue) cueEl.title = exactDue;
    }
    row.appendChild(cueEl);

    row.addEventListener("click", () => {
      openTaskDrawer(id, row);
    });
    return row;
  }

  function renderHeroTaskCard(task) {
    const id = taskIdOf(task);
    const statusLower = String(task?.status || "queued").trim().toLowerCase();
    const overdue = isTaskOverdue(task);
    const assignedToAgent = isAssignedToAgent(task);

    const cardClasses = ["hero-card"];
    if (overdue) cardClasses.push("is-overdue");
    else if (statusLower === "running") cardClasses.push("is-running");
    else if (statusLower === "blocked") cardClasses.push("is-blocked");

    const card = el("article", cardClasses.join(" "));
    card.dataset.taskId = id;
    card.setAttribute("aria-label", "먼저 할 일");

    const eyebrow = el("div", "hero-card-eyebrow");
    eyebrow.appendChild(el("span", "hero-label", "먼저 할 일"));
    if (shouldShowPriorityBadge(task.priority)) {
      eyebrow.appendChild(el("span", "hero-urgent-badge", labelForPriority(task.priority)));
    }
    card.appendChild(eyebrow);

    const titleBtn = el("button", "hero-title-btn", String(task.title || "(제목 없음)"));
    titleBtn.type = "button";
    titleBtn.dataset.taskId = id;
    titleBtn.addEventListener("click", () => {
      openTaskDrawer(id, titleBtn);
    });
    card.appendChild(titleBtn);

    const why = getHeroWhyReason(task);
    const reasonClass = why.tone === "normal" ? "hero-reason" : `hero-reason is-${why.tone}`;
    const reasonEl = el("p", reasonClass, why.text);
    const dueVal = task.due_at ?? task.due_date;
    if (dueVal) {
      const exactDue = formatDateTime(dueVal);
      if (exactDue) reasonEl.title = exactDue;
    }
    card.appendChild(reasonEl);

    const ctaRow = el("div", "hero-cta-row");
    const spec = assignedToAgent ? null : getPrimaryActionSpec(statusLower);
    const ctaBtn = el("button", "btn btn-primary hero-cta-btn");
    ctaBtn.type = "button";
    if (spec) {
      ctaBtn.textContent = spec.label;
      ctaBtn.disabled = state.heroActionInFlight;
      ctaBtn.addEventListener("click", () => {
        if (spec.opensCompleteSheet) {
          openTaskDrawer(id, ctaBtn, { openCompleteForm: true });
        } else {
          runHeroPrimaryAction(id, spec);
        }
      });
    } else {
      ctaBtn.textContent = "내용 보기";
      ctaBtn.addEventListener("click", () => {
        openTaskDrawer(id, ctaBtn);
      });
    }
    ctaRow.appendChild(ctaBtn);
    card.appendChild(ctaRow);

    if (state.heroActionError && state.heroActionErrorTaskId === id) {
      const errEl = el("p", "inline-error hero-error", state.heroActionError);
      errEl.setAttribute("role", "alert");
      card.appendChild(errEl);
    }

    return card;
  }

  async function runHeroPrimaryAction(id, spec) {
    if (!id || !spec || state.heroActionInFlight) return;
    state.heroActionInFlight = true;
    state.heroActionError = "";
    state.heroActionErrorTaskId = "";
    renderTasks();
    try {
      const res = await apiFetch(`/api/me/tasks/${encodeURIComponent(id)}/status`, {
        method: "POST",
        body: JSON.stringify(spec.payload),
      });
      if (res.status === 401) {
        setSignedOut();
        return;
      }
      if (!res.ok) {
        state.heroActionError = errorTextFrom(res.data, "상태를 바꾸지 못했습니다.");
        state.heroActionErrorTaskId = id;
        return;
      }
      if (res.data && typeof res.data === "object") {
        const updatedTask = res.data.task && typeof res.data.task === "object" ? res.data.task : res.data;
        if (taskIdOf(updatedTask)) {
          const idx = state.tasks.findIndex((t) => taskIdOf(t) === id);
          if (idx >= 0) state.tasks[idx] = { ...state.tasks[idx], ...updatedTask };
          state.taskDetails.set(id, { ...(state.taskDetails.get(id) || {}), ...updatedTask });
        }
      }
      if (spec.notice) {
        state.lastNoticeByTask.set(id, spec.notice);
      }
      renderTasks();
      await refreshTasks({ silent: true });
    } catch (err) {
      const info = describeHubDisconnectKo(err);
      state.heroActionError = `${info.headline} · ${info.retryNotice}`;
      state.heroActionErrorTaskId = id;
    } finally {
      state.heroActionInFlight = false;
      if (!state.signedOut) renderTasks();
    }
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
      const cards = Array.from(listEl.querySelectorAll(".task-card, .task-row-compact"));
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
      const byTask = panel.querySelector(
        `.hero-title-btn[data-task-id="${cssEscMe(snap.taskId)}"], .task-row-compact[data-task-id="${cssEscMe(snap.taskId)}"], .task-card[data-task-id="${cssEscMe(snap.taskId)}"]`
      );
      if (isFocusableVisibleMe(byTask)) target = byTask;
    }
    if (!target && snap.listId && snap.listIndex >= 0) {
      const listEl = $(snap.listId);
      if (listEl && !listEl.hidden) {
        const cards = Array.from(listEl.querySelectorAll(".task-card, .task-row-compact")).filter((c) => isFocusableVisibleMe(c));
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

    if (state.loadedOnce && !state.signedOut) {
      updateBlockedDepsSnapshot(taskMap);
    }
    renderAwayChangesStrip(taskMap);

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

    todoItems.sort(compareTodoUrgency);

    const total = todoItems.length + waitingOthersItems.length;
    const closedCount = closedTasks.length;

    const heroItem = todoItems.length > 0 ? todoItems[0] : null;
    const remainingTodoItems = todoItems.length > 1 ? todoItems.slice(1) : [];

    $("tabTasksCount").textContent = String(total);
    const countHeading = $("tasksCountHeading");
    if (countHeading) {
      countHeading.textContent = `할 일 ${total}개`;
    }

    let summary = `할 일 ${total}개 · 할 차례 ${todoItems.length} · 다른 사람을 기다리는 중 ${waitingOthersItems.length}`;
    if (overdueCount > 0) {
      summary += ` · 기한 지남 ${overdueCount}`;
    }
    $("summaryLine").textContent = summary;

    const overviewHead = $("tasksOverviewHead");
    if (overviewHead) overviewHead.hidden = total === 0 && closedCount === 0;
    $("loadingSkeleton").hidden = true;
    $("emptyAllView").hidden = total > 0 || closedCount > 0;
    $("emptyActiveNotice").hidden = !(total === 0 && closedCount > 0);

    const heroSlot = $("heroTaskSlot");
    if (heroSlot) {
      if (heroItem) {
        heroSlot.replaceChildren(renderHeroTaskCard(heroItem.task));
        heroSlot.hidden = false;
      } else {
        heroSlot.replaceChildren();
        heroSlot.hidden = true;
      }
    }

    const showTodoList = remainingTodoItems.length > 0;
    const showWaitingList = waitingOthersItems.length > 0;
    $("taskSections").hidden = !(showTodoList || showWaitingList);

    $("section-todo").hidden = !showTodoList;
    $("count-todo").textContent = String(remainingTodoItems.length);
    const todoFrag = document.createDocumentFragment();
    for (const item of remainingTodoItems) {
      todoFrag.appendChild(renderCompactTodoRow(item.task));
    }
    $("list-todo").replaceChildren(todoFrag);
    $("empty-todo").hidden = true;

    $("section-waiting-others").hidden = !showWaitingList;
    $("count-waiting-others").textContent = String(waitingOthersItems.length);
    const waitingFrag = document.createDocumentFragment();
    for (const item of waitingOthersItems) {
      waitingFrag.appendChild(renderTaskCard(item.task, item.cls));
    }
    $("list-waiting-others").replaceChildren(waitingFrag);
    $("empty-waiting-others").hidden = true;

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
      const dot = el("span", item.done ? "checklist-dot is-done" : "checklist-dot");
      dot.setAttribute("aria-hidden", "true");
      li.appendChild(dot);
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

    const completeFormEl = $("completeForm");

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
      if (state.completeFormOpenFor === id) state.completeFormOpenFor = null;
      $("blockForm").hidden = true;
      if (completeFormEl) completeFormEl.hidden = true;
      blockToggleBtn.setAttribute("aria-expanded", "false");
      primaryBtnEl.removeAttribute("aria-expanded");
      primaryBtnEl.removeAttribute("aria-controls");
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
      if (state.completeFormOpenFor === id) state.completeFormOpenFor = null;
      $("blockForm").hidden = true;
      if (completeFormEl) completeFormEl.hidden = true;
      blockToggleBtn.setAttribute("aria-expanded", "false");
      primaryBtnEl.removeAttribute("aria-expanded");
      primaryBtnEl.removeAttribute("aria-controls");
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
      if (state.completeFormOpenFor === id) state.completeFormOpenFor = null;
      $("blockForm").hidden = true;
      if (completeFormEl) completeFormEl.hidden = true;
      blockToggleBtn.setAttribute("aria-expanded", "false");
      primaryBtnEl.removeAttribute("aria-expanded");
      primaryBtnEl.removeAttribute("aria-controls");
      actionsSectionEl.hidden = false;
    } else {
      agentNoticeEl.textContent = "";
      agentNoticeEl.hidden = true;
      waitingReviewEl.hidden = true;
      const spec = getPrimaryActionSpec(statusLower);
      state.primaryActionSpec = spec;
      const canShowCompleteSheet = Boolean(spec && spec.opensCompleteSheet);
      if (!canShowCompleteSheet && state.completeFormOpenFor === id) {
        state.completeFormOpenFor = null;
      }
      const completeOpen = canShowCompleteSheet && state.completeFormOpenFor === id;
      if (spec) {
        primaryBtnEl.textContent = spec.label;
        primaryBtnEl.disabled = state.completeSubmitInFlight;
        if (canShowCompleteSheet) {
          primaryBtnEl.setAttribute("aria-controls", "completeForm");
          primaryBtnEl.setAttribute("aria-expanded", String(completeOpen));
        } else {
          primaryBtnEl.removeAttribute("aria-expanded");
          primaryBtnEl.removeAttribute("aria-controls");
        }
        primaryWrapEl.hidden = completeOpen;
      } else {
        primaryWrapEl.hidden = true;
        primaryBtnEl.removeAttribute("aria-expanded");
        primaryBtnEl.removeAttribute("aria-controls");
      }
      if (completeFormEl) {
        completeFormEl.hidden = !completeOpen;
        if (completeOpen) {
          renderCompleteCriteria(task, checklist);
        }
      }
      const canShowBlock = statusLower !== "blocked";
      const canShowHandToAgent = hasConnectedAgentDevice();
      blockToggleBtn.hidden = !canShowBlock;
      blockToggleBtn.disabled = state.completeSubmitInFlight;
      handToAgentBtn.hidden = !canShowHandToAgent;
      handToAgentBtn.disabled = state.completeSubmitInFlight;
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
      const noteInput = $("completeNoteInput");
      if (noteInput) noteInput.value = state.completeDrafts.get(id) || "";
      showError("drawerActionError", "");
      setFieldError("blockReasonInput", "blockError", "");
      setFieldError("commentInput", "commentError", "");
      setFieldError("completeNoteInput", "completeError", "");
    }
  }

  function renderCompleteCriteria(task, checklist) {
    const id = taskIdOf(task);
    const wrap = $("completeCriteriaWrap");
    const listEl = $("completeCriteriaList");
    if (!wrap || !listEl) return;
    if (!Array.isArray(checklist) || checklist.length === 0) {
      listEl.replaceChildren();
      wrap.hidden = true;
      return;
    }
    let checkedSet = state.completeChecks.get(id);
    if (!checkedSet) {
      checkedSet = new Set();
      state.completeChecks.set(id, checkedSet);
    }
    const frag = document.createDocumentFragment();
    checklist.forEach((item, idx) => {
      const li = el("li", "");
      const checked = checkedSet.has(idx);
      const toggle = el("button", "complete-check-toggle");
      toggle.type = "button";
      toggle.setAttribute("aria-pressed", String(checked));
      toggle.appendChild(el("span", "complete-check-text", item.text));
      toggle.appendChild(el("span", "complete-check-state", checked ? "확인함" : "확인"));
      toggle.addEventListener("click", () => {
        const nextChecked = !checkedSet.has(idx);
        if (nextChecked) checkedSet.add(idx);
        else checkedSet.delete(idx);
        toggle.setAttribute("aria-pressed", String(nextChecked));
        const stateEl = toggle.querySelector(".complete-check-state");
        if (stateEl) stateEl.textContent = nextChecked ? "확인함" : "확인";
      });
      li.appendChild(toggle);
      frag.appendChild(li);
    });
    listEl.replaceChildren(frag);
    wrap.hidden = false;
  }

  function openCompleteSheet(id) {
    const task = findTaskById(id);
    if (!task) return;
    const statusLower = String(task.status || "").toLowerCase();
    if (statusLower !== "running" || isAssignedToAgent(task)) return;
    state.blockFormOpenFor = null;
    $("blockForm").hidden = true;
    $("btnBlockToggle").setAttribute("aria-expanded", "false");
    state.completeFormOpenFor = id;
    setFieldError("completeNoteInput", "completeError", "");
    const noteInput = $("completeNoteInput");
    if (noteInput) noteInput.value = state.completeDrafts.get(id) || "";
    renderDrawerData(task, { preserveInputs: true });
    if (noteInput && isFocusableVisibleMe(noteInput)) {
      noteInput.focus();
    }
  }

  function closeCompleteSheet(options = {}) {
    const id = state.selectedTaskId;
    state.completeFormOpenFor = null;
    const form = $("completeForm");
    if (form) form.hidden = true;
    setFieldError("completeNoteInput", "completeError", "");
    const current = id ? findTaskById(id) : null;
    if (current && !$("taskDrawer").hidden) {
      renderDrawerData(current, { preserveInputs: true });
    }
    if (options.restoreFocus) {
      const trigger = $("drawerPrimaryActionBtn");
      if (isFocusableVisibleMe(trigger)) trigger.focus();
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
    if (state.loadedOnce && !state.signedOut) {
      const tMap = new Map();
      for (const tk of state.tasks) {
        const tid = taskIdOf(tk);
        if (tid) tMap.set(tid, tk);
      }
      renderAwayChangesStrip(tMap);
    }
  }

  function openTaskDrawer(id, triggerEl, options = {}) {
    const task = findTaskById(id);
    if (!task) return;
    state.lastFocusedBeforeDrawer = triggerEl || document.activeElement;
    state.lastFocusedTaskId = id;
    state.selectedTaskId = id;
    markAwayTaskRead(id);
    const statusLower = String(task.status || "").toLowerCase();
    if (options.openCompleteForm && statusLower === "running" && !isAssignedToAgent(task)) {
      state.completeFormOpenFor = id;
      state.blockFormOpenFor = null;
    } else {
      state.completeFormOpenFor = null;
    }
    renderTasks();
    renderDrawerData(task, { preserveInputs: false });
    $("drawerBackdrop").hidden = false;
    $("taskDrawer").hidden = false;
    document.body.classList.add("drawer-open");
    if (options.openCompleteForm && state.completeFormOpenFor === id && isFocusableVisibleMe($("completeNoteInput"))) {
      $("completeNoteInput").focus();
    } else {
      $("drawerCloseBtn").focus();
    }
    fetchTaskDetail(id);
  }

  function closeDrawer(options = {}) {
    $("drawerBackdrop").hidden = true;
    $("taskDrawer").hidden = true;
    document.body.classList.remove("drawer-open");
    const lastTaskId = state.lastFocusedTaskId;
    state.selectedTaskId = null;
    state.blockFormOpenFor = null;
    state.completeFormOpenFor = null;
    state.lastFocusedTaskId = null;
    const cards = document.querySelectorAll(".task-card.is-selected, .task-row-compact.is-selected");
    cards.forEach((c) => c.classList.remove("is-selected"));
    if (!options.skipFocusRestore) {
      let restoreEl = state.lastFocusedBeforeDrawer;
      if (!isFocusableVisibleMe(restoreEl) && lastTaskId) {
        const panel = $("panelTasks");
        if (panel && !panel.hidden) {
          const fallback = panel.querySelector(
            `.hero-title-btn[data-task-id="${cssEscMe(lastTaskId)}"], .task-row-compact[data-task-id="${cssEscMe(lastTaskId)}"], .task-card[data-task-id="${cssEscMe(lastTaskId)}"]`
          );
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
    const overviewHead = $("tasksOverviewHead");
    if (overviewHead && !state.loadedOnce) overviewHead.hidden = true;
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
      loadPushConfig();
    }
    if (window.location.hash === "#push") {
      const pushEl = $("push");
      if (pushEl && typeof pushEl.scrollIntoView === "function") {
        pushEl.scrollIntoView({ behavior: "smooth", block: "start" });
      }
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

  async function handleCompleteSubmit(ev) {
    ev.preventDefault();
    const id = state.selectedTaskId;
    if (!id || state.completeSubmitInFlight) return;
    const currentTask = findTaskById(id);
    if (!currentTask || String(currentTask.status || "").toLowerCase() !== "running" || isAssignedToAgent(currentTask)) {
      return;
    }

    state.completeSubmitInFlight = true;
    showError("drawerActionError", "");
    setFieldError("completeNoteInput", "completeError", "");

    const noteInput = $("completeNoteInput");
    const note = noteInput ? noteInput.value.trim() : "";
    const submitBtn = $("btnCompleteSubmit");
    const cancelBtn = $("btnCompleteCancel");
    const extraBtns = [$("btnBlockToggle"), $("btnHandToAgent")].filter(Boolean);
    if (submitBtn) submitBtn.disabled = true;
    if (cancelBtn) cancelBtn.disabled = true;
    extraBtns.forEach((b) => { b.disabled = true; });

    try {
      if (note && state.completePostedNoteByTask.get(id) !== note) {
        const cRes = await apiFetch(`/api/me/tasks/${encodeURIComponent(id)}/comments`, {
          method: "POST",
          body: JSON.stringify({ body: note }),
        });
        if (cRes.status === 401) {
          setSignedOut();
          return;
        }
        if (cRes.status === 403) {
          setFieldError("completeNoteInput", "completeError", errorTextFrom(cRes.data, "이 작업을 수행할 권한이 없습니다."));
          await refreshTasks({ silent: true });
          await fetchTaskDetail(id);
          return;
        }
        if (!cRes.ok) {
          setFieldError("completeNoteInput", "completeError", errorTextFrom(cRes.data, "메모를 남기지 못했습니다. 다시 시도해 주세요."));
          return;
        }
        state.completePostedNoteByTask.set(id, note);
        state.completeDrafts.delete(id);
        if (noteInput) noteInput.value = "";
        if (cRes.data && typeof cRes.data === "object") {
          const cur = state.taskDetails.get(id) || findTaskById(id) || {};
          const prevComments = Array.isArray(cur.comments) ? cur.comments : [];
          const newComment = cRes.data.comment || {
            author: state.profile?.displayName || "나",
            body: note,
            created_at: Date.now(),
          };
          state.taskDetails.set(id, { ...cur, comments: [...prevComments, newComment] });
        }
      }

      const sRes = await apiFetch(`/api/me/tasks/${encodeURIComponent(id)}/status`, {
        method: "POST",
        body: JSON.stringify({ status: "verifying" }),
      });
      if (sRes.status === 401) {
        setSignedOut();
        return;
      }
      if (sRes.status === 403) {
        setFieldError("completeNoteInput", "completeError", errorTextFrom(sRes.data, "이 작업을 수행할 권한이 없습니다."));
        await refreshTasks({ silent: true });
        await fetchTaskDetail(id);
        return;
      }
      if (!sRes.ok) {
        setFieldError("completeNoteInput", "completeError", errorTextFrom(sRes.data, "상태를 바꾸지 못했습니다. 다시 시도해 주세요."));
        return;
      }
      if (sRes.data && typeof sRes.data === "object") {
        const updatedTask = sRes.data.task && typeof sRes.data.task === "object" ? sRes.data.task : sRes.data;
        if (taskIdOf(updatedTask)) {
          const idx = state.tasks.findIndex((t) => taskIdOf(t) === id);
          if (idx >= 0) state.tasks[idx] = { ...state.tasks[idx], ...updatedTask };
          state.taskDetails.set(id, { ...(state.taskDetails.get(id) || {}), ...updatedTask });
        }
      }

      state.completeFormOpenFor = null;
      state.completeDrafts.delete(id);
      state.completeChecks.delete(id);
      state.completePostedNoteByTask.delete(id);
      state.lastNoticeByTask.set(id, OWNER_CONFIRM_NOTICE);
      if (noteInput) noteInput.value = "";
      const form = $("completeForm");
      if (form) form.hidden = true;
      renderTasks();
      await refreshTasks({ silent: true });
      await fetchTaskDetail(id);
    } catch (err) {
      const info = describeHubDisconnectKo(err);
      setFieldError("completeNoteInput", "completeError", `${info.headline} · ${info.retryNotice}`);
    } finally {
      state.completeSubmitInFlight = false;
      if (submitBtn) submitBtn.disabled = false;
      if (cancelBtn) cancelBtn.disabled = false;
      extraBtns.forEach((b) => { b.disabled = false; });
      const current = findTaskById(id);
      if (current && state.selectedTaskId === id && !$("taskDrawer").hidden) {
        renderDrawerData(current, { preserveInputs: true });
      }
    }
  }

  async function handleCommentSubmit(ev) {
    ev.preventDefault();
    const id = state.selectedTaskId;
    if (!id) return;
    setFieldError("commentInput", "commentError", "");
    const input = $("commentInput");
    const body = input.value.trim();
    if (!body) {
      setFieldError("commentInput", "commentError", "댓글 내용을 입력해 주세요.");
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

  function stopPairCountdown() {
    if (state.pairTimerId !== null) {
      window.clearInterval(state.pairTimerId);
      state.pairTimerId = null;
    }
  }

  function formatPairMmSs(totalSec) {
    const s = Math.max(0, Math.floor(totalSec));
    const mm = String(Math.floor(s / 60)).padStart(2, "0");
    const ss = String(s % 60).padStart(2, "0");
    return `${mm}:${ss}`;
  }

  function tickPairCountdown() {
    const elCount = $("pairCountdown");
    if (!elCount || !state.pairExpiresMs) {
      stopPairCountdown();
      return;
    }
    const left = Math.max(0, Math.ceil((state.pairExpiresMs - Date.now()) / 1000));
    if (left <= 0) {
      stopPairCountdown();
      elCount.textContent = "만료됨 · 새 코드를 발급해 주세요";
      elCount.classList.add("expired");
      return;
    }
    elCount.classList.remove("expired");
    elCount.textContent = `남은 시간 ${formatPairMmSs(left)} · 1회용`;
  }

  function closePairDeviceDialog() {
    stopPairCountdown();
    const dlg = $("pairDeviceDialog");
    const bd = $("pairDeviceBackdrop");
    if (dlg) dlg.hidden = true;
    if (bd) bd.hidden = true;
    showError("pairDeviceError", "");
    const status = $("pairCopyStatus");
    if (status) status.textContent = "";
  }

  async function requestPairCode() {
    if (state.pairBusy) return;
    state.pairBusy = true;
    const reissueBtn = $("reissuePairBtn");
    const resultBox = $("pairResultBox");
    const copyStatus = $("pairCopyStatus");
    showError("pairDeviceError", "");
    if (copyStatus) copyStatus.textContent = "";
    if (reissueBtn) {
      reissueBtn.disabled = true;
      reissueBtn.textContent = "발급 중...";
    }
    try {
      const res = await apiFetch("/api/access/pair", {
        method: "POST",
        body: JSON.stringify({}),
      });
      if (!res.ok || !res.data || typeof res.data.code !== "string" || !res.data.code.trim()) {
        if (resultBox) resultBox.hidden = true;
        showError("pairDeviceError", errorTextFrom(res.data, "1회용 코드를 발급하지 못했습니다."));
        return;
      }
      const code = res.data.code.trim();
      const ttl = Number(res.data.ttl_sec) > 0 ? Number(res.data.ttl_sec) : 300;
      const parsedExp = res.data.expires_at ? Date.parse(res.data.expires_at) : NaN;
      const expiresMs = Number.isFinite(parsedExp) ? parsedExp : Date.now() + ttl * 1000;
      const rawFrag = typeof res.data.pair_fragment === "string" ? res.data.pair_fragment.trim() : "";
      const frag = /^#pair=[A-Za-z0-9-]{4,16}$/i.test(rawFrag) ? rawFrag : `#pair=${code}`;
      const origin = window.location.origin === "null" ? "" : window.location.origin;
      const url = `${origin}${window.location.pathname}${frag}`;

      state.pairCode = code;
      state.pairUrl = url;
      state.pairExpiresMs = expiresMs;

      $("pairCodeOutput").textContent = code;
      $("pairLinkOutput").textContent = url;
      if (resultBox) resultBox.hidden = false;

      stopPairCountdown();
      tickPairCountdown();
      state.pairTimerId = window.setInterval(tickPairCountdown, 1000);
    } catch (err) {
      if (resultBox) resultBox.hidden = true;
      showDisconnectError("pairDeviceError", err);
    } finally {
      state.pairBusy = false;
      if (reissueBtn) {
        reissueBtn.disabled = false;
        reissueBtn.textContent = "새 코드 발급";
      }
    }
  }

  function openPairDeviceDialog() {
    const dlg = $("pairDeviceDialog");
    const bd = $("pairDeviceBackdrop");
    if (!dlg || !bd) return;
    bd.hidden = false;
    dlg.hidden = false;
    $("closePairDialogBtn")?.focus();
    requestPairCode();
  }

  async function copyPairText(text, okMessage) {
    const status = $("pairCopyStatus");
    if (!text) return;
    try {
      await navigator.clipboard.writeText(text);
      if (status) status.textContent = okMessage;
    } catch {
      if (status) status.textContent = "직접 선택해서 복사해 주세요.";
    }
  }

  function urlBase64ToUint8Array(base64String) {
    const padding = "=".repeat((4 - (base64String.length % 4)) % 4);
    const base64 = (base64String + padding).replace(/-/g, "+").replace(/_/g, "/");
    const rawData = window.atob(base64);
    const outputArray = new Uint8Array(rawData.length);
    for (let i = 0; i < rawData.length; i += 1) {
      outputArray[i] = rawData.charCodeAt(i);
    }
    return outputArray;
  }

  function isPushSupported() {
    return (
      typeof window !== "undefined" &&
      "serviceWorker" in navigator &&
      "PushManager" in window &&
      "Notification" in window
    );
  }

  function setPushNotice(msg) {
    const node = $("pushNotice");
    if (!node) return;
    if (!msg) {
      node.textContent = "";
      node.hidden = true;
      return;
    }
    node.textContent = String(msg);
    node.hidden = false;
  }

  function renderPushState(options = {}) {
    const pill = $("pushStatusPill");
    const input = $("pushToggleInput");
    const hint = $("pushHint");
    if (!pill || !input || !hint) return;

    const hintText = options.hint;
    input.disabled = state.pushBusy || !state.pushServerEnabled || !state.pushSupported;
    input.checked = Boolean(state.pushSubscribed);

    pill.classList.remove("is-on", "is-muted");
    if (!state.pushConfigLoaded) {
      pill.textContent = "확인 중";
      pill.classList.add("is-muted");
      hint.textContent = hintText || "알림 설정을 불러오는 중입니다...";
      return;
    }
    if (!state.pushServerEnabled) {
      pill.textContent = "꺼짐(서버)";
      pill.classList.add("is-muted");
      hint.textContent = hintText || "서버에 알림 설정(VAPID 키)이 아직 꺼져 있어요";
      return;
    }
    if (!state.pushSupported) {
      pill.textContent = "미지원";
      pill.classList.add("is-muted");
      hint.textContent = hintText || "이 브라우저에서는 휴대폰 알림을 지원하지 않아요";
      return;
    }
    if (Notification.permission === "denied") {
      pill.textContent = "권한 차단";
      pill.classList.add("is-muted");
      input.checked = false;
      hint.textContent = hintText || "브라우저 알림 권한이 차단되어 있어요. 브라우저 설정에서 허용해 주세요.";
      return;
    }
    if (state.pushSubscribed) {
      pill.textContent = "켜짐";
      pill.classList.add("is-on");
      hint.textContent = hintText || "확인할 일이 생기면 이 기기로 알림을 보내요. 스위치를 누르면 바로 꺼집니다.";
      return;
    }
    pill.textContent = "꺼짐";
    hint.textContent = hintText || "스위치를 켜면 확인할 일이 생겼을 때 이 기기로 알림을 받아요.";
  }

  async function loadPushConfig() {
    state.pushSupported = isPushSupported();
    state.pushConfigLoaded = false;
    state.pushServerEnabled = false;
    state.pushPublicKey = "";
    state.pushSubscribed = false;
    showError("pushError", "");
    setPushNotice("");
    renderPushState();

    let res;
    try {
      res = await apiFetch("/api/push/config");
    } catch {
      state.pushConfigLoaded = true;
      renderPushState({ hint: "서버에 알림 설정(VAPID 키)이 아직 꺼져 있어요" });
      return;
    }

    if (res.status === 404 || res.status === 405 || !res.ok || !res.data || res.data.enabled !== true) {
      state.pushConfigLoaded = true;
      renderPushState({ hint: "서버에 알림 설정(VAPID 키)이 아직 꺼져 있어요" });
      return;
    }

    const publicKey =
      (typeof res.data.public_key === "string" && res.data.public_key.trim()) ||
      (typeof res.data.publicKey === "string" && res.data.publicKey.trim()) ||
      (typeof res.data.vapid_public_key === "string" && res.data.vapid_public_key.trim()) ||
      (typeof res.data.vapidPublicKey === "string" && res.data.vapidPublicKey.trim()) ||
      "";

    if (!publicKey) {
      state.pushConfigLoaded = true;
      renderPushState({ hint: "서버에 알림 설정(VAPID 키)이 아직 꺼져 있어요" });
      return;
    }

    state.pushServerEnabled = true;
    state.pushPublicKey = publicKey;
    state.pushConfigLoaded = true;

    if (state.pushSupported) {
      try {
        const reg = await navigator.serviceWorker.register("/sw.js");
        const existing = await reg.pushManager.getSubscription();
        const serverPrefEnabled =
          res.data.prefs && typeof res.data.prefs.enabled === "boolean"
            ? res.data.prefs.enabled
            : null;
        state.pushSubscribed = Boolean(existing) && serverPrefEnabled !== false;
      } catch {
        state.pushSubscribed = false;
      }
    }

    renderPushState();
  }

  async function handlePushToggleChange(ev) {
    const input = ev && ev.target ? ev.target : $("pushToggleInput");
    const wantEnabled = Boolean(input && input.checked);
    if (!state.pushServerEnabled || !state.pushSupported || state.pushBusy) {
      renderPushState();
      return;
    }

    state.pushBusy = true;
    showError("pushError", "");
    setPushNotice("");
    renderPushState();

    try {
      if (!wantEnabled) {
        const prefRes = await apiFetch("/api/push/prefs", {
          method: "POST",
          body: JSON.stringify({ enabled: false }),
        });
        const reg = await navigator.serviceWorker.getRegistration("/sw.js");
        const existing = reg ? await reg.pushManager.getSubscription() : null;
        if (existing) {
          await apiFetch("/api/push/subscriptions", {
            method: "DELETE",
            body: JSON.stringify({ endpoint: existing.endpoint }),
          }).catch(() => null);
          await existing.unsubscribe().catch(() => false);
        }
        state.pushSubscribed = false;
        if (!prefRes.ok && prefRes.status !== 404 && prefRes.status !== 405) {
          showError("pushError", errorTextFrom(prefRes.data, "알림 설정을 저장하지 못했어요. 잠시 후 다시 시도해 주세요."));
        } else {
          setPushNotice("휴대폰 알림을 껐어요.");
        }
        return;
      }

      const permission = await Notification.requestPermission();
      if (permission !== "granted") {
        state.pushSubscribed = false;
        showError("pushError", "브라우저 알림 권한이 허용되지 않았어요.");
        return;
      }

      await navigator.serviceWorker.register("/sw.js");
      const readyReg = await navigator.serviceWorker.ready;
      let sub = await readyReg.pushManager.getSubscription();
      if (!sub) {
        sub = await readyReg.pushManager.subscribe({
          userVisibleOnly: true,
          applicationServerKey: urlBase64ToUint8Array(state.pushPublicKey),
        });
      }

      const subRes = await apiFetch("/api/push/subscriptions", {
        method: "POST",
        body: JSON.stringify(sub.toJSON()),
      });
      if (!subRes.ok) {
        showError("pushError", errorTextFrom(subRes.data, "알림 구독을 등록하지 못했어요. 잠시 후 다시 시도해 주세요."));
        state.pushSubscribed = false;
        return;
      }

      const prefRes = await apiFetch("/api/push/prefs", {
        method: "POST",
        body: JSON.stringify({ enabled: true }),
      });
      if (!prefRes.ok && prefRes.status !== 404 && prefRes.status !== 405) {
        showError("pushError", errorTextFrom(prefRes.data, "알림 설정을 저장하지 못했어요."));
        state.pushSubscribed = false;
        return;
      }

      state.pushSubscribed = true;
      setPushNotice("휴대폰 알림을 켰어요.");
    } catch {
      state.pushSubscribed = false;
      showError("pushError", "알림 설정을 변경하는 중 문제가 발생했어요. 잠시 후 다시 시도해 주세요.");
    } finally {
      state.pushBusy = false;
      renderPushState();
    }
  }

  async function handleLogout() {
    showError("topbarError", "");
    const confirmed = window.confirm("로그아웃할까요?\n다시 들어오려면 대표의 새 링크가 필요해요");
    if (!confirmed) return;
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

    const accountMenuBtn = $("accountMenuBtn");
    const accountMenu = $("accountMenu");
    if (accountMenuBtn && accountMenu) {
      accountMenuBtn.addEventListener("click", () => {
        setAccountMenuOpen(!state.accountMenuOpen, { focusItem: state.accountMenuOpen ? null : "first" });
      });
      accountMenuBtn.addEventListener("keydown", (ev) => {
        if (isImeComposing(ev)) return;
        if (ev.key === "ArrowDown") {
          ev.preventDefault();
          setAccountMenuOpen(true, { focusItem: "first" });
        } else if (ev.key === "ArrowUp") {
          ev.preventDefault();
          setAccountMenuOpen(true, { focusItem: "last" });
        } else if (ev.key === "Escape" && state.accountMenuOpen) {
          ev.preventDefault();
          setAccountMenuOpen(false, { restoreFocus: true });
        }
      });
      accountMenu.addEventListener("keydown", (ev) => {
        if (isImeComposing(ev)) return;
        const items = getAccountMenuItems();
        if (items.length === 0) return;
        const idx = items.indexOf(document.activeElement);
        if (ev.key === "ArrowDown") {
          ev.preventDefault();
          items[(idx + 1) % items.length].focus();
        } else if (ev.key === "ArrowUp") {
          ev.preventDefault();
          items[(idx - 1 + items.length) % items.length].focus();
        } else if (ev.key === "Home") {
          ev.preventDefault();
          items[0].focus();
        } else if (ev.key === "End") {
          ev.preventDefault();
          items[items.length - 1].focus();
        } else if (ev.key === "Escape") {
          ev.preventDefault();
          setAccountMenuOpen(false, { restoreFocus: true });
        } else if (ev.key === "Tab") {
          setAccountMenuOpen(false);
        }
      });
      document.addEventListener("click", (ev) => {
        if (!state.accountMenuOpen) return;
        const wrap = $("accountMenuWrap");
        if (wrap && !wrap.contains(ev.target)) {
          setAccountMenuOpen(false);
        }
      });
    }

    const menuRefreshBtn = $("menuRefreshBtn");
    if (menuRefreshBtn) {
      menuRefreshBtn.addEventListener("click", () => {
        setAccountMenuOpen(false, { restoreFocus: true });
        refreshTasks({ includeDetail: true });
      });
    }
    const menuOpenOtherDeviceBtn = $("menuOpenOtherDeviceBtn");
    if (menuOpenOtherDeviceBtn) {
      menuOpenOtherDeviceBtn.addEventListener("click", () => {
        setAccountMenuOpen(false);
        openPairDeviceDialog();
      });
    }
    $("closePairDialogBtn")?.addEventListener("click", closePairDeviceDialog);
    $("pairDeviceBackdrop")?.addEventListener("click", closePairDeviceDialog);
    $("reissuePairBtn")?.addEventListener("click", requestPairCode);
    $("copyPairCodeBtn")?.addEventListener("click", () => copyPairText(state.pairCode, "코드가 복사되었습니다."));
    $("copyPairLinkBtn")?.addEventListener("click", () => copyPairText(state.pairUrl, "링크가 복사되었습니다."));
    $("logoutBtn").addEventListener("click", () => {
      setAccountMenuOpen(false);
      handleLogout();
    });
    $("pushToggleInput")?.addEventListener("change", handlePushToggleChange);
    $("closedMoreBtn").addEventListener("click", () => {
      state.closedVisibleCount += CLOSED_PAGE_SIZE;
      renderTasks();
    });

    $("drawerBackdrop").addEventListener("click", () => closeDrawer());
    $("drawerCloseBtn").addEventListener("click", () => closeDrawer());

    document.addEventListener("keydown", (ev) => {
      if (isImeComposing(ev)) return;
      const pairDlg = $("pairDeviceDialog");
      if (ev.key === "Escape" && pairDlg && !pairDlg.hidden) {
        ev.preventDefault();
        closePairDeviceDialog();
        return;
      }
      if (ev.key === "Escape" && state.accountMenuOpen) {
        ev.preventDefault();
        setAccountMenuOpen(false, { restoreFocus: true });
        return;
      }
      const drawer = $("taskDrawer");
      if (!drawer || drawer.hidden) return;
      if (ev.key === "Escape") {
        ev.preventDefault();
        const completeForm = $("completeForm");
        const blockForm = $("blockForm");
        if (completeForm && !completeForm.hidden) {
          closeCompleteSheet({ restoreFocus: true });
          return;
        }
        if (blockForm && !blockForm.hidden) {
          state.blockFormOpenFor = null;
          blockForm.hidden = true;
          $("btnBlockToggle").setAttribute("aria-expanded", "false");
          setFieldError("blockReasonInput", "blockError", "");
          if (isFocusableVisibleMe($("btnBlockToggle"))) $("btnBlockToggle").focus();
          return;
        }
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
    $("completeNoteInput").addEventListener("keydown", guardImeEnterSubmit);

    $("drawerPrimaryActionBtn").addEventListener("click", () => {
      const spec = state.primaryActionSpec;
      if (!spec) return;
      if (spec.opensCompleteSheet && state.selectedTaskId) {
        openCompleteSheet(state.selectedTaskId);
        return;
      }
      updateTaskStatus(spec.payload, spec.notice);
    });

    $("completeNoteInput").addEventListener("input", () => {
      if (state.selectedTaskId) {
        state.completeDrafts.set(state.selectedTaskId, $("completeNoteInput").value);
      }
      setFieldError("completeNoteInput", "completeError", "");
    });
    $("completeForm").addEventListener("submit", handleCompleteSubmit);
    $("btnCompleteCancel").addEventListener("click", () => closeCompleteSheet({ restoreFocus: true }));

    $("btnBlockToggle").addEventListener("click", () => {
      const id = state.selectedTaskId;
      if (!id) return;
      const currentTask = findTaskById(id);
      if (currentTask && CLOSED_STATUSES.has(String(currentTask.status || "").toLowerCase())) {
        return;
      }
      const form = $("blockForm");
      const openNow = form.hidden;
      if (openNow && state.completeFormOpenFor === id) {
        state.completeFormOpenFor = null;
        $("completeForm").hidden = true;
      }
      form.hidden = !openNow;
      state.blockFormOpenFor = openNow ? id : null;
      $("btnBlockToggle").setAttribute("aria-expanded", String(openNow));
      setFieldError("blockReasonInput", "blockError", "");
      if (openNow) {
        $("blockReasonInput").value = state.blockDrafts.get(id) || "";
        $("blockReasonInput").focus();
      }
      if (currentTask) renderDrawerData(currentTask, { preserveInputs: true });
    });

    $("btnBlockCancel").addEventListener("click", () => {
      state.blockFormOpenFor = null;
      $("blockForm").hidden = true;
      $("btnBlockToggle").setAttribute("aria-expanded", "false");
      setFieldError("blockReasonInput", "blockError", "");
      if (isFocusableVisibleMe($("btnBlockToggle"))) $("btnBlockToggle").focus();
    });

    $("blockReasonInput").addEventListener("input", () => {
      if (state.selectedTaskId) {
        state.blockDrafts.set(state.selectedTaskId, $("blockReasonInput").value);
      }
      setFieldError("blockReasonInput", "blockError", "");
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
        setFieldError("blockReasonInput", "blockError", "막힌 이유를 한 줄로 입력해 주세요.");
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
      setFieldError("commentInput", "commentError", "");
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
