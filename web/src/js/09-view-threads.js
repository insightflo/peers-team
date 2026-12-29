
  // =========================================================
  // 뷰 ⑤ 결정·논의 & 뷰 ⑥ 팀원·장치 (모노라인 SVG 토폴로지)
  // =========================================================
  function impactBadgesHtml(item) {
    const tags = new Set();
    if (item.milestone_id) tags.add(`마일스톤 ${item.milestone_id}`);
    const areas = resolveAreaNames(item);
    if (areas.length) tags.add(`영역: ${areas.join(' ↔ ')}`);
    if (item.task_id) tags.add(`과제 ${item.task_id}`);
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

  function decisionCardInboxActionsHtml(it) {
    if (it.kind === 'task_proposal') {
      return `<div class="thr-card-acts"><button type="button" class="btn xs primary" data-proposal-approve="${esc(it.refId)}" title="제안된 과제를 승인해 프로젝트에 반영합니다">제안 승인</button></div>`;
    }
    if (it.kind === 'member_check') {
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
    const thrMap = new Map();
    state.threads.forEach(t => thrMap.set(t.thread_id, t));
    const items = [];
    const seen = new Set();

    // 스레드 기반 항목
    state.threads.forEach(t => {
      if (!matchSearch(t.thread_id, t.title, t.area_name, t.task_id)) return;
      seen.add(`thread:${t.thread_id}`);
      const isCrit = t.severity === 'critical' || t.status === 'needs_human' || t.kind === 'blocker';
      const isResolved = t.status === 'resolved' || t.status === 'deferred';
      const lane = isResolved ? 'resolved' : isCrit ? 'immediate' : 'cross';
      const areas = [...new Set([t.area_name || t.area_id, ...parseList(t.related_areas)].filter(Boolean))];
      const ageHrs = Math.max(0, Math.round((Date.now() - Number(t.updated_at || t.created_at || Date.now())) / 3600000));
      items.push({
        uid: `THR:${t.thread_id}`,
        kind: 'thread',
        refId: t.thread_id,
        title: t.title,
        lane,
        severity: t.severity || 'warn',
        status: t.status,
        areas,
        ageHrs,
        commentCount: t.comment_count || 0,
        resolution: t.resolution,
        raw: t
      });
    });

    // 인박스 관문/차단 항목 (중복 제거)
    (state.inbox || []).forEach(ib => {
      if (ib.kind === 'thread' && seen.has(`thread:${ib.ref_id}`)) return;
      const meta = (ib.meta && typeof ib.meta === 'object') ? ib.meta : {};
      const conflictIdsTxt = Array.isArray(meta.conflicting_task_ids) ? meta.conflicting_task_ids.join(' ') : '';
      if (!matchSearch(ib.id, ib.title, ib.area_name, ib.ref_id, meta.fork_id, meta.reporter_host_id, meta.target_head, meta.task_title, conflictIdsTxt)) return;
      const areas = [...new Set([ib.area_name || ib.area_id, ...(ib.meta?.affected_areas || [])].filter(Boolean))];
      const ageHrs = Math.max(0, Math.round((Date.now() - Number(ib.created_at || Date.now())) / 3600000));
      const lane = (ib.severity === 'critical' || ib.kind === 'blocked_task') ? 'immediate' : 'gate';
      items.push({
        uid: `IB:${ib.id}`,
        kind: ib.kind,
        refId: ib.ref_id,
        title: ib.title,
        lane,
        severity: ib.severity || 'warn',
        status: ib.kind,
        areas,
        ageHrs,
        commentCount: ib.meta?.comment_count || 0,
        blockReason: ib.kind === 'blocked_task' ? resolveBlockReasonLabel(ib) : '',
        resolution: null,
        raw: ib
      });
    });
    return items;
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
        approveLabel: '승인 · 영역 활성화',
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
          headline: `${relInbox.meta?.proposer_name || '초대된 팀원'}가 [${relInbox.meta?.task_title || thread.title}] 작업 제안을 올렸습니다 — 승인이 필요합니다`,
          code: `task: ${relInbox.ref_id} · proposed_by: ${relInbox.meta?.proposed_by_person_id || '-'}\n승인하면 제안된 과제가 프로젝트에 반영됩니다`,
          approveLabel: '제안 승인',
          waitingOn
        };
      }
      if (relInbox.kind === 'member_check') {
        return {
          kind: 'member_check',
          targetId: relInbox.ref_id,
          headline: `[${relInbox.meta?.task_title || thread.title}] 초대된 팀원 작업의 검증 확인이 필요합니다`,
          code: `task: ${relInbox.ref_id} · 상태: verifying\n팀원 장치가 제출한 증거(evidence)를 주인 컴퓨터에서 확인해야 합니다`,
          approveLabel: '확인 · 과제 상세 열기',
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
        headline: `${thread.created_by || '에이전트'}가 [${thread.title}] 안건에 대한 대표 결단(ADR)을 기다리고 있습니다`,
        code: `thread: ${thread.thread_id} · severity: ${thread.severity || 'critical'}\nimpact_areas: ${areas.join(' ↔ ') || 'shared'} · kind: ${thread.kind || 'decision'}`,
        approveLabel: '승인 · ADR 확정',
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
      return `<button type="button" class="inline-task-card is-orphan" data-md-task="${esc(id)}" title="과제 ${esc(id)} 인스펙터 열기"><span class="itc-status" aria-hidden="true">과제</span><span class="itc-id">${esc(id)}</span><span class="itc-title">과제 상세 보기</span></button>`;
    }
    const st = String(t.status || 'planned');
    const ST_LBL = {
      planned: '예정', queued: '대기', assigned: '할당', running: '실행중', in_progress: '진행중',
      verifying: '검증중', verified: '검증됨', review: '리뷰중', done: '완료', blocked: '차단',
      failed: '실패', at_risk: '위험', cancelled: '취소', paused: '일시중지', active: '진행중'
    };
    const stLbl = ST_LBL[st] || st;
    return `<button type="button" class="inline-task-card" data-md-task="${esc(id)}" title="${esc(truncText(t.title || id, 90))} — 과제 인스펙터 열기"><span class="itc-status s-${esc(st)}">${esc(stLbl)}</span><span class="itc-id">${esc(id)}</span><span class="itc-title">${esc(truncText(t.title || '', 48))}</span>${t.assignee_id ? `<span class="itc-assignee">@${esc(truncText(t.assignee_id, 16))}</span>` : ''}</button>`;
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
      .replace(/\b(T-[A-Z0-9]{6,})\b/g, '<button type="button" class="md-ref-chip" data-md-task="$1">$1</button>')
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
        ? '<span class="db-badge db-human">' + icoSvg('shield', 12) + ' 팀원 검증 확인 필요</span>'
        : calmWait
          ? (gate.waitingOn === 'external'
            ? '<span class="db-badge db-calm">⏳ 외부 응답 대기 중</span>'
            : '<span class="db-badge db-calm">' + icoSvg('gear', 12) + ' 에이전트 작업 중</span>')
          : prof.waitingKind === 'human'
            ? '<span class="db-badge db-human">' + icoSvg('user', 12) + ' 대표 결단 필요</span>'
            : prof.waitingKind === 'external'
              ? '<span class="db-badge db-calm">⏳ 외부 응답 대기 중</span>'
              : '<span class="db-badge db-calm">' + icoSvg('gear', 12) + ' 에이전트 작업 중</span>';
    const impacts = areaNames.length ? areaNames : ['공통 영역'];
    const defaultOptIdx = Math.max(0, prof.options.findIndex(o => o.recommended));
    const optionHtml = prof.options.length ? `
      <div class="db-section-label">선택지</div>
      <div class="db-opts" role="radiogroup" aria-label="결정 선택지">${prof.options.map((o, i) => {
        const isDefault = i === defaultOptIdx;
        return `<label class="db-opt db-opt-radio"><input type="radio" name="dbriefOpt" value="${esc(o.id)}" data-opt-label="${esc(o.label)}" ${isDefault ? 'checked' : ''}><span><b>${esc(o.label)}</b>${o.recommended ? ' <span class="badge ok">★ 추천</span>' : ''}${o.detail ? `<small>${esc(o.detail)}</small>` : ''}</span></label>`;
      }).join('')}</div>` : '';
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
      ? '확인 버튼으로 과제 상세를 열어 증거를 검토하고, 문제가 없으면 과제를 완료로 전환할 수 있습니다.'
      : unstructuredHuman && !thr?.approve_effect && !thr?.approval_effect
        ? '미등록 — 아래 버튼으로 에이전트에 선택지·효과 정리를 요청하거나 직접 결론을 입력하세요.'
        : prof.approveEffect;
    const waitReason = String(prof.waitingReason || prof.summary || prof.question || gate.headline || '').trim();
    const waitBox = calmWait
      ? `<div class="db-wait-box"><b>대기 사유:</b> ${esc(truncText(waitReason, 240) || '외부 응답·승인 대기 중')}</div>`
      : `<div class="db-wait-box"><b>대기 대상:</b> ${esc(prof.waitingLabel)} · ${prof.waitingKind === 'human' ? '사람의 승인 또는 보류가 필요합니다.' : '아직 사람이 즉시 개입하지 않아도 되는 대기 상태입니다.'}</div>`;
    const approveLabel = unstructuredHuman
      ? '직접 결론 입력·확정'
      : calmWait
        ? '해결 완료 처리'
        : (prof.options.length > 0 && gate.kind === 'thread_resolve' ? '선택한 안으로 확정' : gate.approveLabel);
    const openAdrAttr = (unstructuredHuman || calmWait) ? ' data-open-adr="1"' : '';
    return `
      <div class="decision-brief${calmWait ? ' wait-card-external' : ''}" id="inlineWaitCard">
        <div class="db-badge-row">${waitBadge}${areaPill}</div>
        <div class="db-title">10초 결단 브리프</div>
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
          ${(prof.waitingKind !== 'human' || calmWait) ? `<button type="button" class="btn sm" id="btnWaitSwitchHuman">대표 결단으로 전환</button>` : ''}
          ${unstructuredHuman ? (() => { const briefPending = Boolean(state.briefReqInFlight && thr && state.briefReqInFlight.has(thr.thread_id)); return `<button type="button" class="btn sm primary" id="btnRequestDecisionBrief"${briefPending ? ' disabled' : ''}>${briefPending ? '요청 전송 중...' : '에이전트에 정리 요청'}</button><button type="button" class="btn sm ghost" id="btnMarkExternalWait">외부 대기</button>`; })() : ''}
          <button type="button" class="btn sm ${unstructuredHuman ? '' : 'primary'}" id="btnInlineApprove" data-gate-kind="${esc(gate.kind)}" data-gate-target="${esc(gate.targetId)}"${openAdrAttr}>${esc(approveLabel)}</button>
          <button type="button" class="btn sm danger-outline" id="btnInlineRejectToggle">반려</button>
          <button type="button" class="btn sm ghost" id="btnInlineSnooze">1시간 보류</button>
        </div>
        <div class="wait-reject-box db-wait-reject" id="inlineRejectBox" hidden>
          <input type="text" id="inlineRejectInput" placeholder="반려 사유 또는 수정 요청을 입력하세요...">
          <button type="button" class="btn sm danger" id="btnInlineRejectSubmit" data-gate-kind="${esc(gate.kind)}" data-gate-target="${esc(gate.targetId)}">반려 전송</button>
        </div>
      </div>`;
  }

  function renderThreadsRoomHtml(items) {
    const triage = loadThreadTriagePrefs();
    state.roomKindFilter = state.roomKindFilter || 'all';
    const threads = state.threads.filter(t => matchSearch(t.thread_id, t.title, t.area_name, t.task_id));
    const catCounts = {
      immediate: items.filter(i => i.lane === 'immediate').length,
      gate: items.filter(i => i.lane === 'gate').length,
      cross: items.filter(i => i.lane === 'cross').length,
      resolved: items.filter(i => i.lane === 'resolved').length,
      pinned: threads.filter(t => triage.pinned.has(t.thread_id)).length,
      snoozed: threads.filter(t => Boolean(triage.snoozed[t.thread_id])).length,
    };

    const laneOfThread = t => {
      if (t.status === 'resolved' || t.status === 'deferred') return 'resolved';
      if (t.severity === 'critical' || t.status === 'needs_human' || t.kind === 'blocker') return 'immediate';
      return 'cross';
    };

    let filteredThreads = state.roomCategory === 'all'
      ? threads.filter(t => !triage.snoozed[t.thread_id])
      : state.roomCategory === 'pinned'
        ? threads.filter(t => triage.pinned.has(t.thread_id))
        : state.roomCategory === 'snoozed'
          ? threads.filter(t => Boolean(triage.snoozed[t.thread_id]))
          : state.roomCategory === 'gate'
            ? threads.filter(t => (state.inbox || []).some(ib => ib.ref_id === t.thread_id || (t.task_id && ib.ref_id === t.task_id) || (t.area_id && ib.area_id === t.area_id)))
            : threads.filter(t => laneOfThread(t) === state.roomCategory);
    if (state.roomKindFilter !== 'all') {
      filteredThreads = filteredThreads.filter(t => String(t.kind || 'discussion') === state.roomKindFilter);
    }
    const decisionWeight = t => {
      if (t.status === 'needs_human' || t.kind === 'blocker') return 0;
      if (t.kind === 'risk' || t.severity === 'critical') return 1;
      if (t.kind === 'decision' || t.kind === 'agreement') return 2;
      if (t.status === 'resolved' || t.status === 'deferred') return 5;
      return 3;
    };
    filteredThreads = [...filteredThreads].sort((a, b) => {
      const pinDiff = Number(triage.pinned.has(b.thread_id)) - Number(triage.pinned.has(a.thread_id));
      if (pinDiff !== 0) return pinDiff;
      const urgencyDiff = decisionWeight(a) - decisionWeight(b);
      if (urgencyDiff !== 0) return urgencyDiff;
      return Number(b.updated_at || b.created_at || 0) - Number(a.updated_at || a.created_at || 0);
    });

    let activeThr = threads.find(t => t.thread_id === state.activeThreadId) || filteredThreads[0] || threads[0] || null;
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

    const peers = allPeerMembers();
    const displayPeers = peers.length ? peers : [
      { peer_id: 'a1-coder', role: 'coder', host_name: 'A1', host_status: 'active', host_presence: 'online' },
      { peer_id: 'mac-coder', role: 'coder', host_name: 'Mac', host_status: 'active', host_presence: 'online' },
      { peer_id: 'mac-verifier', role: 'verifier', host_name: 'Mac', host_status: 'active', host_presence: 'online' },
      { peer_id: 'win-coder', role: 'coder', host_name: 'Win', host_status: 'active', host_presence: 'online' }
    ];

    const impactAreas = thrObj ? resolveAreaNames(thrObj) : [];
    const waitingOn = String(thrObj?.waiting_on || '').toLowerCase() || (thrObj?.status === 'needs_human' ? 'human' : 'none');
    const waitingUnresolved = Boolean(thrObj) && thrObj.status !== 'resolved' && thrObj.status !== 'deferred';
    const waitingIsExternal = waitingUnresolved && waitingOn === 'external';
    const waitingIsAgent = waitingUnresolved && waitingOn === 'agent';
    const waitingReason = String(thrObj?.waiting_reason || '').replace(/\s+/g, ' ').trim();
    const waitingStatusText = waitingIsExternal
      ? `⏳ 외부 대기${waitingReason ? ` — ${truncText(waitingReason, 42)}` : ''}`
      : waitingIsAgent
        ? `에이전트 진행 중${waitingReason ? ` — ${truncText(waitingReason, 42)}` : ''}`
        : '';
    const statusPill = !thrObj ? ''
      : (thrObj.status === 'resolved' || thrObj.status === 'deferred') ? `<span class="badge ok">${icoSvg('check', 11)} ADR 확정</span>`
      : waitingIsExternal ? `<span class="badge warn" title="${esc(waitingReason || '외부 응답·승인 대기 중')}">${esc(waitingStatusText)}</span>`
      : waitingIsAgent ? `<span class="badge indigo" title="${esc(waitingReason || '에이전트 작업 진행 중')}">${esc(waitingStatusText)}</span>`
      : (thrObj.severity === 'critical' || thrObj.status === 'needs_human') ? `<span class="badge danger">${icoSvg('alert', 11)} 즉시 결단</span>`
      : `<span class="badge indigo">${icoSvg('chat', 11)} 협의 중</span>`;
    // MOB3-R03-2: 상세바에는 전체 제목 대신 컴팩트 상태 칩 (제목은 바로 아래 .room-head .room-title 에서 래핑 노출)
    const mobStatusChip = !thrObj ? { cls: 'indigo', txt: icoSvg('chat', 11) + ' 협의 중' }
      : (thrObj.status === 'resolved' || thrObj.status === 'deferred') ? { cls: 'ok', txt: icoSvg('check', 11) + ' ADR 확정' }
      : waitingIsExternal ? { cls: 'warn', txt: waitingStatusText }
      : waitingIsAgent ? { cls: 'indigo', txt: waitingStatusText }
      : (thrObj.severity === 'critical' || thrObj.status === 'needs_human') ? { cls: 'danger', txt: icoSvg('alert', 11) + ' 즉시 결단' }
      : { cls: 'indigo', txt: icoSvg('chat', 11) + ' 협의 중' };

    // 스트림 메시지 목록 (원글 + 코멘트)
    const streamMsgs = [];
    if (thrObj) {
      streamMsgs.push({
        key: `${thrObj.thread_id}:root`,
        author: thrObj.created_by || linkedTask?.assignee_id || 'a1-coder',
        role: `${thrObj.area_name || thrObj.area_id || 'core'} · 발제`,
        at: thrObj.created_at,
        body: thrObj.description || thrObj.body || `[${thrObj.title}] 안건 논의를 시작합니다. ${impactAreas.map(a => `@${a}`).join(' ')} 확인 부탁드립니다.`,
        isRoot: true
      });
      comments.forEach((c, idx) => {
        const isHuman = String(c.author || '').toLowerCase() === 'human' || c.author === '대표';
        const peerInfo = displayPeers.find(p => p.peer_id === c.author);
        streamMsgs.push({
          key: `${thrObj.thread_id}:c:${c.comment_id || idx}`,
          author: isHuman ? '대표 (PM)' : (c.author || 'agent'),
          rawAuthor: c.author || 'agent',
          role: isHuman ? 'PM · 의사결정' : `${peerInfo?.host_name || 'agent'} · ${humanRoleLabel(peerInfo?.role || 'coder')}`,
          at: c.created_at,
          body: c.body || '',
          isHuman
        });
      });
    }

    const visibleMsgs = state.roomPeerFilter
      ? streamMsgs.filter(m => String(m.rawAuthor || m.author).toLowerCase().includes(state.roomPeerFilter.toLowerCase()) || String(m.body).toLowerCase().includes(`@${state.roomPeerFilter.toLowerCase()}`))
      : streamMsgs;

    const approvalGate = findInlineApprovalGate(thrObj, linkedTask, linkedArea);
    const showDecisionCard = Boolean(approvalGate);
    const mentionAreas = [...new Set([...state.areas.map(a => a.name).filter(Boolean), 'api', 'web', 'shared', 'docs', 'infra'])].slice(0, 7);

    const mobRoomPane = thrObj && state.mobRoomPane === 'detail' ? 'detail' : 'list';
    const isActPin = thrObj ? triage.pinned.has(thrObj.thread_id) : false;
    const isActSnoozed = thrObj ? Boolean(triage.snoozed[thrObj.thread_id]) : false;
    const tldrSummary = String(thrObj?.resolution || thrObj?.description || thrObj?.body || thrObj?.title || '').replace(/\s+/g, ' ').trim();
    const tldrImpact = [
      impactAreas.length ? impactAreas.join(' ↔ ') : '',
      linkedTask ? linkedTask.task_id : '',
      linkedTask?.pr_number ? `PR #${linkedTask.pr_number}` : ''
    ].filter(Boolean).join(' · ') || '공통 영역';
    const tldrNeed = !thrObj ? '안건 선택 대기'
      : (thrObj.status === 'resolved' || thrObj.status === 'deferred') ? '확정 완료 — 전파된 결정 확인'
      : (waitingIsExternal || waitingIsAgent) ? waitingStatusText
      : (thrObj.status === 'needs_human' || thrObj.severity === 'critical' || thrObj.kind === 'blocker') ? '즉시 결단 필요 — 대표 승인/보류 대기'
      : '협의 진행 중 — 의견 수렴 후 확정';
    const tldrCompact = `${thrObj?.title || '안건'} · ${tldrNeed}`;

    return `
      <div class="room-shell" data-mob-room="${mobRoomPane}">
        <aside class="room-rail">
          <div class="room-rail-scroll">
            <div class="room-rail-sec room-ch-sec">
              <div class="room-rail-hdr"><span>안건 채널</span><span class="mono">${threads.length}</span></div>
              <div class="room-ch-list mob-scroll-strip" role="tablist" aria-label="논의 채널 필터">
                <button type="button" class="ch-btn ${state.roomCategory === 'all' ? 'active' : ''}" data-room-cat="all">
                  <span class="ch-left"><span class="ch-hash">#</span><span class="ch-title">전체</span></span>
                  <span class="ch-cnt">${threads.length}</span>
                </button>
                <button type="button" class="ch-btn ${state.roomCategory === 'immediate' ? 'active' : ''}" data-room-cat="immediate">
                  <span class="ch-left"><span class="ch-hash">#</span><span class="ch-title">긴급</span></span>
                  <span class="ch-cnt ${catCounts.immediate ? 'crit' : ''}">${catCounts.immediate}</span>
                </button>
                <button type="button" class="ch-btn ${state.roomCategory === 'gate' ? 'active' : ''}" data-room-cat="gate">
                  <span class="ch-left"><span class="ch-hash">#</span><span class="ch-title">승인</span></span>
                  <span class="ch-cnt ${catCounts.gate ? 'warn' : ''}">${catCounts.gate}</span>
                </button>
                <button type="button" class="ch-btn ${state.roomCategory === 'cross' ? 'active' : ''}" data-room-cat="cross">
                  <span class="ch-left"><span class="ch-hash">#</span><span class="ch-title">영역</span></span>
                  <span class="ch-cnt">${catCounts.cross}</span>
                </button>
                <button type="button" class="ch-btn ${state.roomCategory === 'resolved' ? 'active' : ''}" data-room-cat="resolved">
                  <span class="ch-left"><span class="ch-hash">#</span><span class="ch-title">ADR</span></span>
                  <span class="ch-cnt ${catCounts.resolved ? 'ok' : ''}">${catCounts.resolved}</span>
                </button>
                <button type="button" class="ch-btn ${state.roomCategory === 'pinned' ? 'active' : ''}" data-room-cat="pinned">
                  <span class="ch-left"><span class="ch-hash">★</span><span class="ch-title">핀</span></span>
                  <span class="ch-cnt">${catCounts.pinned}</span>
                </button>
                <button type="button" class="ch-btn ${state.roomCategory === 'snoozed' ? 'active' : ''}" data-room-cat="snoozed">
                  <span class="ch-left"><span class="ch-hash">${icoSvg('snooze', 12)}</span><span class="ch-title">스누즈</span></span>
                  <span class="ch-cnt">${catCounts.snoozed}</span>
                </button>
              </div>
            </div>

            <div class="room-rail-sec room-sub-sec">
              <div class="room-rail-hdr bulk-hdr"><span>안건 서브룸 (${filteredThreads.length})</span><button type="button" class="btn xs ${state.bulkThreadMode ? 'active' : ''}" id="btnToggleBulkThreads" aria-pressed="${state.bulkThreadMode ? 'true' : 'false'}" title="여러 스레드를 한 번에 선택해 일괄 지시를 보냅니다">${state.bulkThreadMode ? '선택 취소' : '다중 선택'}</button></div>
              <div class="room-kind-strip mob-scroll-strip${state._mobKindStripOpen || (state.roomKindFilter || 'all') !== 'all' ? ' mob-kind-open' : ''}" id="roomKindStrip" role="group" aria-label="스레드 유형 필터">
                ${['all', 'blocker', 'risk', 'decision', 'discussion'].map(k => `<button type="button" class="room-kind-pill ${state.roomKindFilter === k ? 'active' : ''}" data-room-kind="${k}">${k === 'all' ? '전체' : k === 'blocker' ? '차단' : k === 'risk' ? '리스크' : k === 'decision' ? '결단' : '논의'}</button>`).join('')}
              </div>
              ${filteredThreads.map(t => {
                const isAct = activeThr && activeThr.thread_id === t.thread_id;
                const isCrit = t.severity === 'critical' || t.status === 'needs_human';
                const isRes = t.status === 'resolved' || t.status === 'deferred';
                const isPin = triage.pinned.has(t.thread_id);
                const isSnoozed = Boolean(triage.snoozed[t.thread_id]);
                const isUnread = !isAct && Number(t.updated_at || t.created_at || 0) > Number(triage.read[t.thread_id] || 0);
                const areaLbl = resolveAreaNames(t)[0] || 'core';
                const kindLbl = uxiThreadKindLabel(t.kind);
                const snippet = String(t.resolution || t.description || t.body || '').replace(/\s+/g, ' ').trim();
                const timeLbl = fmtTimeAgo(t.updated_at || t.created_at);
                const isBulkChecked = state.bulkThreadIds.has(t.thread_id);
                return `
                  <div class="room-sub-row ${state.bulkThreadMode ? 'bulk-on' : ''}">
                    ${state.bulkThreadMode ? `<label class="bulk-thr-check" title="${esc(t.title)} 일괄 선택"><input type="checkbox" data-bulk-thread="${esc(t.thread_id)}" ${isBulkChecked ? 'checked' : ''} aria-label="${esc(truncText(t.title, 30))} 스레드 일괄 선택에 포함"></label>` : ''}
                    <div class="room-quick-tri">
                      <button type="button" class="tri-mini-btn ${isPin ? 'on' : ''}" data-tri-pin="${esc(t.thread_id)}" title="${isPin ? '핀 해제 (P)' : '핀 고정 (P)'}" aria-label="스레드 핀 토글">${isPin ? '★' : '☆'}</button>
                      <button type="button" class="tri-mini-btn ${isSnoozed ? 'on' : ''}" data-tri-snooze="${esc(t.thread_id)}" title="${isSnoozed ? '스누즈 해제' : '1시간 스누즈'}" aria-label="스레드 스누즈">${icoSvg('snooze', 12)}</button>
                    </div>
                    <button type="button" class="ch-btn ${isAct ? 'active' : ''}" data-room-thread="${esc(t.thread_id)}" data-thread-id="${esc(t.thread_id)}">
                      <span class="room-thr-row-top">
                        <span class="ch-left">
                          ${isUnread ? '<span class="unread-dot" title="미확인 업데이트"></span>' : `<span class="dot ${isRes ? 'ok' : isCrit ? 'danger' : 'warn'}" style="width:7px;height:7px;flex-shrink:0"></span>`}
                          <span class="ch-title"><span class="mob-thr-area-pill">${esc(areaLbl)}</span><span class="desk-thr-area-txt">${isPin ? '★ ' : ''}${esc(areaLbl)} · </span>${isPin ? '<span class="mob-thr-pin-ico">★ </span>' : ''}${esc(t.title)}</span>
                        </span>
                        <span class="ch-cnt">${t.comment_count || 0}</span>
                      </span>
                      <span class="mob-thr-meta">
                        <span class="badge ${isCrit ? 'danger' : isRes ? 'ok' : 'indigo'}">${esc(kindLbl)}</span>
                        ${snippet ? `<span class="mob-thr-snip">${esc(truncText(snippet, 42))}</span>` : ''}
                        <span class="mob-thr-time">${esc(timeLbl)}</span>
                      </span>
                    </button>
                  </div>
                `;
              }).join('') || '<div class="muted" style="font-size:12px;padding:12px;text-align:center">표시할 논의 스레드가 없습니다</div>'}
              ${state.bulkThreadMode ? `
                <div class="bulk-rail-bar" role="group" aria-label="스레드 일괄 선택 액션">
                  <span class="bulk-rail-cnt" id="bulkRailCnt">${state.bulkThreadIds.size}개 선택</span>
                  <button type="button" class="btn sm primary" id="btnBulkCompose" ${state.bulkThreadIds.size ? '' : 'disabled'}>일괄 지시 작성</button>
                  <button type="button" class="btn sm" id="btnBulkCancel">취소</button>
                </div>
              ` : ''}
              ${state.bulkThreadMode ? '' : '<button type="button" class="btn xs" id="btnRailNewChannel" style="margin-top:6px;width:100%">+ 새 안건 열기</button>'}
            </div>

            <div class="room-rail-sec">
              <details class="uxi-dm-collapse">
                <summary><span>에이전트 1:1 메시지 (${displayPeers.length})</span></summary>
                <div style="display:flex;flex-direction:column;gap:3px;padding-top:3px">
                  ${displayPeers.map(p => {
                    const isAct = state.roomPeerFilter === p.peer_id;
                    const mp = resolveMemberHostPresence(p);
                    const online = mp.presence === 'online';
                    const presLbl = mp.presence === 'online'
                      ? 'online'
                      : mp.presence === 'slow'
                        ? '응답 지연'
                        : mp.presence === 'silent'
                          ? (mp.silentMinutes !== null ? `${mp.silentMinutes}분째 신호 없음` : '신호 없음')
                          : mp.presence === 'revoked'
                            ? '해지됨'
                            : '아직 신호 없음';
                    return `
                      <button type="button" class="peer-dm-btn ${isAct ? 'active' : ''}" data-room-peer="${esc(p.peer_id)}">
                        ${agentAvatarHtml(p.peer_id, 26, true, online)}
                        <div class="peer-dm-meta">
                          <div class="peer-dm-name"><span>${esc(p.peer_id)}</span><span class="mono muted" style="font-size:9.5px">${esc(p.host_name || '')}</span></div>
                          <div class="peer-dm-sub">${esc(humanRoleLabel(p.role || 'coder'))} · ${esc(presLbl)}</div>
                        </div>
                      </button>
                    `;
                  }).join('')}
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
                  <button type="button" class="btn xs emerald" id="btnToggleAdrDrawer">ADR 요약 · 확정</button>
                </div>
              </div>
              <details class="mob-room-meta-acc"${isMobileViewport() ? '' : ' open'}>
                <summary>안건 정보 · ADR</summary>
                <div class="mob-room-meta-body">
                  <div class="room-head-sub">
                    <div style="display:flex;align-items:center;gap:6px;flex-wrap:wrap;min-width:0">
                      ${impactAreas.length ? `<span class="badge cyan">${esc(impactAreas.join(' ↔ '))}</span>` : ''}
                      ${linkedTask ? `<button type="button" class="md-ref-chip" data-md-task="${esc(linkedTask.task_id)}" title="연결된 과제 인스펙터 열기">과제 ${esc(linkedTask.task_id)} ↗</button>` : ''}
                      ${linkedArea ? `<button type="button" class="md-ref-chip" data-md-area="${esc(linkedArea.area_id)}" title="연결된 영역 인스펙터 열기">영역 ${esc(linkedArea.name)} ↗</button>` : ''}
                      ${state.roomPeerFilter ? `<button type="button" class="badge warn" id="btnClearPeerFilter" style="cursor:pointer">필터: ${esc(state.roomPeerFilter)} ✕</button>` : ''}
                    </div>
                    <div class="av-stack" title="참여 에이전트">
                      ${displayPeers.slice(0, 4).map(p => agentAvatarHtml(p.peer_id, 24, false)).join('')}
                      <span class="av-stack-cnt">${displayPeers.length} agents +</span>
                    </div>
                  </div>
                  ${thrObj.resolution ? `
                    <div class="adr-confirmed-card">
                      <div style="display:flex;justify-content:space-between;align-items:center;gap:8px">
                        <span class="badge ok">✓ 확정 ADR</span>
                        <span class="mono muted" style="font-size:11px" title="${esc(thrObj.thread_id)}">${esc(thrObj.decided_by || 'human')} · ${esc(fmtTimeAgo(thrObj.resolved_at || thrObj.updated_at))} · ${esc(fmtHumanId(thrObj.thread_id, 'thread'))}</span>
                      </div>
                      <div style="font-weight:600;line-height:1.4">${esc(thrObj.resolution)}</div>
                    </div>
                  ` : `
                    <div class="adr-banner draft">
                      <div style="display:flex;align-items:center;gap:8px;min-width:0;flex:1">
                        <span class="adr-pill">대표(PM) + AI 에이전트 공동 합의 문서</span>
                        <span style="overflow:hidden;text-overflow:ellipsis;white-space:nowrap">초안 논의 중 · 합의 완료 시 [ADR 요약 · 확정]으로 전 영역에 전파됩니다.</span>
                      </div>
                      <span class="mono muted" style="font-size:11px;flex-shrink:0" title="${esc(thrObj.thread_id)}">${esc(fmtHumanId(thrObj.thread_id, 'thread'))}</span>
                    </div>
                  `}
                </div>
              </details>
              ${thrObj.status !== 'resolved' && !showDecisionCard ? `
                <div class="mob-adr-action-bar" role="group" aria-label="빠른 ADR 결정 액션">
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
                  <label class="wake-chk" for="chkRoomWakeAgent" title="유휴 중인 마지막 응답 에이전트를 깨워 즉시 반응을 받습니다"><input type="checkbox" id="chkRoomWakeAgent" ${state.roomNotifyWake !== false ? 'checked' : ''}><span>에이전트 깨우기</span></label>${showDecisionCard ? '' : '<button type="button" class="btn xs emerald" id="btnRoomAdrQuick">ADR 확정</button>'}
                </div>
                ${state.adrDrawerOpen ? `
                  <div class="adr-inline-panel" id="adrInlinePanel">
                    <div style="display:flex;justify-content:space-between;align-items:center;font:700 11px var(--sans);color:var(--emerald-dark)">
                      <span>ADR 결론 확정 및 전 영역 전파</span>
                      <button type="button" class="btn xs ghost" id="btnCloseAdrInline">✕</button>
                    </div>
                    <textarea id="roomAdrInput" rows="2" placeholder="합의된 아키텍처/실행 결론을 입력하세요...">${esc(thrObj.resolution || '')}</textarea>
                    <div style="display:flex;align-items:center;justify-content:space-between;gap:8px">
                      <label style="font-size:11px;display:flex;align-items:center;gap:5px"><input type="checkbox" id="roomAdrFollowup"> 후속 과제 자동 생성</label>
                      <button type="button" class="btn xs emerald" id="btnRoomAdrSubmit">ADR 확정 · 전파</button>
                    </div>
                  </div>
                ` : ''}
              </div>
            </div>
          ` : `
            <div style="display:grid;place-items:center;height:100%;padding:24px;text-align:center">
              ${renderEmptyCoachingBox({
                title: '열린 논의 채널이 없습니다',
                hint: 'DB·보안·배포 같은 승인 필수 변경이나 설계 합의가 필요할 때 새 안건 채널을 열어 ADR로 확정하세요.',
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
    const curPane = (isMobileViewport() && state.threadViewMode === 'room') ? (state.mobRoomPane || 'list') : 'list';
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
    const items = buildDecisionItems();
    // MOB3-R03-1: 상세 진입 시 [data-thmode] 스위처 행 숨김 (목록 복귀 시 즉시 복원)
    if (el) el.classList.toggle('mob-in-room-detail', curPane === 'detail');

    let bodyHtml = '';
    if (state.threadViewMode === 'room') {
      bodyHtml = renderThreadsRoomHtml(items);
    } else if (state.threadViewMode === 'table') {
      bodyHtml = `
        <div class="tbl-wrap">
          <table>
            <thead><tr><th>ID</th><th>레인</th><th>유형</th><th>제목</th><th>영향 영역</th><th>대기</th></tr></thead>
            <tbody>
              ${items.map(it => `
                <tr data-dec-uid="${esc(it.uid)}" style="cursor:pointer">
                  <td class="mono">${esc(it.refId)}</td>
                  <td><span class="badge ${it.lane === 'immediate' ? 'danger' : it.lane === 'gate' ? 'warn' : it.lane === 'resolved' ? 'ok' : 'indigo'}">${esc(it.lane)}</span></td>
                  <td class="mono">${esc(uxiThreadKindLabel(it.kind))}</td>
                  <td><b>${esc(it.title)}</b>${it.kind === 'blocked_task' ? `<div class="muted" style="font-size:11px">차단 이유: ${esc(resolveBlockReasonLabel(it.raw))}</div>` : ''}${it.kind === 'link_unconfirmed' ? `${renderLinkUnconfirmedMetaHtml(it.raw)}${renderLinkUnconfirmedActionsHtml(it.raw, it.title)}` : ''}${it.kind === 'link_conflict' ? renderLinkConflictMetaHtml(it.raw) : ''}</td>
                  <td>${it.areas.map(a => `<span class="badge">${esc(a)}</span>`).join(' ')}</td>
                  <td class="mono">${it.ageHrs}h</td>
                </tr>
              `).join('')}
            </tbody>
          </table>
        </div>
      `;
    } else if (state.threadViewMode === 'quadrant') {
      // 2x2 영향도 × 긴급도 SVG 사분면 버블맵
      const W = 820, H = 460, padL = 62, padR = 30, padT = 30, padB = 56;
      const plotW = W - padL - padR, plotH = H - padT - padB;
      const midX = padL + plotW / 2, midY = padT + plotH / 2;

      const bubbles = items.map((it, idx) => {
        const urgBase = it.lane === 'immediate' ? 0.78 : it.lane === 'gate' ? 0.62 : it.lane === 'cross' ? 0.35 : 0.18;
        const impBase = Math.min(0.92, 0.25 + it.areas.length * 0.22 + (it.severity === 'critical' ? 0.25 : 0));
        const jitterX = ((idx % 5) - 2) * 0.05;
        const jitterY = ((idx % 3) - 1) * 0.05;
        const ux = Math.max(0.08, Math.min(0.94, urgBase + jitterX));
        const uy = Math.max(0.12, Math.min(0.92, impBase + jitterY));
        const cx = padL + ux * plotW;
        const cy = padT + (1 - uy) * plotH;
        const r = Math.min(32, 16 + it.areas.length * 4 + (it.severity === 'critical' ? 4 : 0));
        const col = it.lane === 'immediate' ? 'var(--red)' : it.lane === 'gate' ? 'var(--amber)' : it.lane === 'resolved' ? 'var(--emerald)' : 'var(--indigo)';
        const isSel = state.selected?.id === it.refId || state.activeThreadId === it.refId;
        const lbl = (it.title || '').slice(0, 12);
        const pillW = Math.max(46, lbl.length * 8 + 14);
        return `
          <g class="quad-bubble" data-dec-uid="${esc(it.uid)}">
            <circle cx="${cx}" cy="${cy}" r="${r}" fill="${col}" fill-opacity="0.18" stroke="${col}" stroke-width="${isSel ? 3 : 1.8}"/>
            <text x="${cx}" y="${cy + 3.5}" text-anchor="middle" font-size="10" font-weight="800" font-family="monospace" fill="var(--text)">${esc(it.refId)}</text>
            ${lbl ? `
              <rect x="${cx - pillW / 2}" y="${cy + r + 3}" width="${pillW}" height="15" rx="7.5" fill="var(--surface-2)" fill-opacity="0.95" stroke="var(--border)" stroke-width="0.8"/>
              <text x="${cx}" y="${cy + r + 13}" text-anchor="middle" font-size="9" font-weight="600" fill="var(--soft)">${esc(lbl)}</text>
            ` : ''}
          </g>
        `;
      }).join('');

      const quadBuckets = [
        { key: 'immediate', label: '긴급·중요', items: items.filter(it => it.lane === 'immediate') },
        { key: 'cross', label: '중요', items: items.filter(it => it.lane === 'cross') },
        { key: 'gate', label: '긴급', items: items.filter(it => it.lane === 'gate') },
        { key: 'resolved', label: '일반', items: items.filter(it => it.lane === 'resolved') },
      ];
      const activeQuadKey = quadBuckets.some(q => q.key === state.mobQuadTab) ? state.mobQuadTab : 'immediate';
      const activeQuad = quadBuckets.find(q => q.key === activeQuadKey) || quadBuckets[0];

      bodyHtml = `
        <div class="quad-box">
          <div class="box-head">
            <span>2×2 파급 범위 × 긴급도 결정 사분면</span>
            <span class="muted" style="font:500 10.5px var(--mono)">버블 크기: 영향 영역 수 · 클릭: 채널 회의실 열기</span>
          </div>
          <div class="mob-quad-view">
            <div class="mob-quad-tabs" role="tablist" aria-label="모바일 4사분면 선택">
              ${quadBuckets.map(q => `
                <button type="button" role="tab" aria-selected="${q.key === activeQuadKey ? 'true' : 'false'}" class="mob-quad-tab ${q.key === activeQuadKey ? 'active' : ''}" data-mob-quad-tab="${q.key}">
                  <span>${q.label}</span>
                  <span class="badge tabular-nums">${q.items.length}</span>
                </button>
              `).join('')}
            </div>
            <div style="display:flex;flex-direction:column;gap:8px">
              ${activeQuad.items.length ? activeQuad.items.map(it => `
                <article class="thread-card" data-dec-uid="${esc(it.uid)}">
                  <div style="display:flex;justify-content:space-between;align-items:center;gap:6px">
                    ${decisionKindBadgeHtml(it)}
                    <span class="mono muted" style="font-size:12px">${esc(it.refId)} · ${it.ageHrs}h</span>
                  </div>
                  <div class="thread-card-title">${esc(it.title)}</div>
                  ${it.kind === 'blocked_task' ? `<div class="muted" style="font-size:11px;margin-top:2px">차단 이유: ${esc(resolveBlockReasonLabel(it.raw))}</div>` : ''}
                  <div style="display:flex;gap:4px;flex-wrap:wrap">
                    ${it.areas.map(a => areaColorBadge(a)).join('')}
                    ${it.commentCount ? `<span class="badge">${icoSvg('chat', 11)} ${it.commentCount}</span>` : ''}
                  </div>
                  ${decisionCardInboxActionsHtml(it)}
                </article>
              `).join('') : '<div class="muted" style="padding:14px;text-align:center;font-size:13px">이 사분면에 해당하는 항목이 없습니다.</div>'}
            </div>
          </div>
          <svg class="quad-svg" viewBox="0 0 ${W} ${H}">
            <rect x="${padL}" y="${padT}" width="${plotW / 2}" height="${plotH / 2}" fill="var(--violet-bg)" fill-opacity="0.7"/>
            <rect x="${midX}" y="${padT}" width="${plotW / 2}" height="${plotH / 2}" fill="var(--red-bg)" fill-opacity="0.75"/>
            <rect x="${padL}" y="${midY}" width="${plotW / 2}" height="${plotH / 2}" fill="var(--emerald-bg)" fill-opacity="0.7"/>
            <rect x="${midX}" y="${midY}" width="${plotW / 2}" height="${plotH / 2}" fill="var(--amber-bg)" fill-opacity="0.75"/>
            <line x1="${midX}" y1="${padT}" x2="${midX}" y2="${padT + plotH}" stroke="var(--border-2)" stroke-dasharray="5 4" stroke-width="1.5"/>
            <line x1="${padL}" y1="${midY}" x2="${padL + plotW}" y2="${midY}" stroke="var(--border-2)" stroke-dasharray="5 4" stroke-width="1.5"/>
            <rect x="${padL}" y="${padT}" width="${plotW}" height="${plotH}" fill="none" stroke="var(--border)" stroke-width="1.5"/>
            <text x="${padL + 12}" y="${padT + 20}" font-size="11" font-weight="700" fill="var(--violet)">신중 설계 · ADR</text>
            <text x="${padL + plotW - 12}" y="${padT + 20}" text-anchor="end" font-size="11" font-weight="700" fill="var(--red)">즉시 결단</text>
            <text x="${padL + 12}" y="${padT + plotH - 12}" font-size="11" font-weight="700" fill="var(--emerald-dark)">모니터링 · 완료</text>
            <text x="${padL + plotW - 12}" y="${padT + plotH - 12}" text-anchor="end" font-size="11" font-weight="700" fill="var(--amber)">빠른 처리 · 승인</text>
            <text x="${padL + plotW / 2}" y="${H - 12}" text-anchor="middle" font-size="11" font-weight="700" fill="var(--soft)">긴급도 (차단 · 대기시간 · 실패 심각도) →</text>
            <text x="18" y="${padT + plotH / 2}" text-anchor="middle" font-size="11" font-weight="700" fill="var(--soft)" transform="rotate(-90 18 ${padT + plotH / 2})">파급 범위 (승인 필수 · 다중 영역) →</text>
            ${bubbles}
          </svg>
        </div>
      `;
    } else {
      // 4-레인 결정 보드
      const lanes = [
        { key: 'immediate', label: icoSvg('alert', 12) + ' 즉시 결단', hint: '승인 필수 · 차단 · 경계위반' },
        { key: 'gate', label: icoSvg('clock', 12) + ' 관문 · 승인 대기', hint: '영역 승인 · PR 머지' },
        { key: 'cross', label: icoSvg('handshake', 12) + ' 교차영역 협의 중', hint: 'open 스레드 · @area' },
        { key: 'resolved', label: icoSvg('check', 12) + ' 확정 ADR', hint: '합의 완료 · 전파됨' }
      ];
      bodyHtml = `
        <div class="mob-lane-pills" role="tablist" aria-label="결정 레일 빠른 이동">
          ${lanes.map((l, idx) => {
            const cnt = items.filter(it => it.lane === l.key).length;
            return `<button type="button" class="mob-lane-pill ${idx === 0 ? 'active' : ''}" data-mob-lane-jump="${l.key}"><span>${l.label}</span><span class="badge tabular-nums">${cnt}</span></button>`;
          }).join('')}
        </div>
        <div class="decision-lanes" id="decisionLanesScroll">
          ${lanes.map(l => {
            const laneItems = items.filter(it => it.lane === l.key);
            return `
              <div class="decision-lane" data-lane-col="${l.key}">
                <div class="lane-head"><span>${l.label}</span><span class="badge">${laneItems.length}</span></div>
                <div class="muted" style="font-size:10px;padding:0 4px">${l.hint}</div>
                ${laneItems.map(it => {
                  const isSel = state.selected?.id === it.refId || state.activeThreadId === it.refId;
                  const agePct = Math.min(100, Math.max(8, it.ageHrs * 4));
                  return `
                    <article class="thread-card ${isSel ? 'selected' : ''}" data-dec-uid="${esc(it.uid)}">
                      <div style="display:flex;justify-content:space-between;align-items:center;gap:4px">
                        ${decisionKindBadgeHtml(it)}
                        <span class="mono muted" style="font-size:10px">${esc(it.refId)} · ${it.ageHrs}h</span>
                      </div>
                      <div class="thread-card-title">${esc(it.title)}</div>
                  ${it.kind === 'blocked_task' ? `<div class="muted" style="font-size:11px;margin-top:2px">차단 이유: ${esc(resolveBlockReasonLabel(it.raw))}</div>` : ''}
                      <div style="display:flex;gap:4px;flex-wrap:wrap">
                        ${it.areas.map(a => areaColorBadge(a)).join('')}
                        ${it.commentCount ? `<span class="badge">${icoSvg('chat', 11)} ${it.commentCount}</span>` : ''}
                      </div>
                      ${decisionCardInboxActionsHtml(it)}
                      <div class="wait-age-track" title="대기 ${it.ageHrs}시간"><div class="wait-age-fill ${it.severity === 'critical' ? 'crit' : ''}" style="width:${agePct}%"></div></div>
                      ${it.resolution ? `<div style="font-size:10.5px;color:var(--emerald-dark);background:var(--emerald-bg);padding:4px 7px;border-radius:6px"><b>ADR:</b> ${esc(it.resolution)}</div>` : ''}
                    </article>
                  `;
                }).join('') || '<div class="muted" style="font-size:11px;padding:6px">항목 없음</div>'}
              </div>
            `;
          }).join('')}
        </div>
      `;
    }

    const triageAll = loadThreadTriagePrefs();
    const unreadCnt = state.threads.filter(t => Number(t.updated_at || t.created_at || 0) > Number(triageAll.read[t.thread_id] || 0)).length;
    const pendingAprCnt = items.filter(i => i.lane === 'immediate' || i.lane === 'gate').length;
    // MOB3-R04-2: 유형 필터 스트립은 기본 접힘 (필터 활성 시에만 펼침 + 활성 배지)
    const mobKindFilterActive = (state.roomKindFilter || 'all') !== 'all';

    el.innerHTML = `
      <div class="toolbar threads-toolbar">
        <div class="toolbar-left mob-threads-tools">
          <div class="seg-pill" id="threadModeSwitch">
            <button type="button" data-thmode="room" class="${state.threadViewMode === 'room' ? 'active' : ''}">회의실 · 채널</button>
            <button type="button" data-thmode="lanes" class="${state.threadViewMode === 'lanes' ? 'active' : ''}">4-레인 결정 보드</button>
            <button type="button" data-thmode="quadrant" class="${state.threadViewMode === 'quadrant' ? 'active' : ''}">2×2 사분면 맵</button>
            <button type="button" data-thmode="table" class="${state.threadViewMode === 'table' ? 'active' : ''}">표 보기</button>
          </div>
          <div class="mob-thread-seg" role="tablist" aria-label="모바일 논의 보기 전환">
            <button type="button" role="tab" aria-selected="${state.threadViewMode === 'room' ? 'true' : 'false'}" class="${state.threadViewMode === 'room' ? 'active' : ''}" data-thmode="room">회의실${unreadCnt ? `<span class="mob-seg-cnt">${unreadCnt}</span>` : ''}</button>
            <button type="button" role="tab" aria-selected="${state.threadViewMode === 'lanes' ? 'true' : 'false'}" class="${state.threadViewMode === 'lanes' ? 'active' : ''}" data-thmode="lanes">4-레인${pendingAprCnt ? `<span class="mob-seg-cnt">${pendingAprCnt}</span>` : ''}</button>
            <button type="button" role="tab" aria-selected="${state.threadViewMode === 'quadrant' ? 'true' : 'false'}" class="${state.threadViewMode === 'quadrant' ? 'active' : ''}" data-thmode="quadrant">사분면</button>
          </div>
          ${state.threadViewMode === 'room' ? `
          <button type="button" class="btn sm mob-thr-filter-btn ${mobKindFilterActive ? 'primary' : ''}" id="btnMobThrFilter" aria-expanded="${state._mobKindStripOpen || mobKindFilterActive ? 'true' : 'false'}" aria-controls="roomKindStrip" title="스레드 유형 필터 (차단·리스크·결단·논의)">필터${mobKindFilterActive ? ' 1' : ''} ▾</button>
          <button type="button" class="btn sm mob-thr-bulk-btn ${state.bulkThreadMode ? 'primary' : ''}" id="btnMobThrBulk" aria-pressed="${state.bulkThreadMode ? 'true' : 'false'}" title="여러 스레드를 한 번에 선택해 일괄 지시">${state.bulkThreadMode ? '선택 취소' : '선택'}</button>` : ''}
        </div>
        <div class="toolbar-right"><button class="btn sm primary" id="btnAddThread">+ 새 논의 열기</button></div>
      </div>
      ${items.length === 0 && state.threadViewMode !== 'room' ? renderEmptyCoachingBox({
        title: '등록된 결정·논의 항목이 없습니다',
        hint: '새 논의를 열거나 에이전트가 open_decision을 호출하면 이 보드에 자동으로 모입니다.',
        ctaAttr: 'data-empty-act="new-thread"',
        ctaLabel: '+ 새 논의 열기',
        guideTab: 'glossary'
      }) : ''}
      ${state.threadViewMode === 'room' ? (() => {
        const proposals = (state.inbox || []).filter(ib => ib.kind === 'task_proposal');
        const linkPending = (state.inbox || []).filter(ib => ib.kind === 'link_unconfirmed');
        const linkConflicts = (state.inbox || []).filter(ib => ib.kind === 'link_conflict');
        const bars = [];
        if (linkPending.length) {
          bars.push(`<div class="uxi-link-bar" role="region" aria-label="통과 연결 확인 대기">
            <div class="uxi-link-bar-head">통과 연결 확인 대기 <b class="tabular-nums">${linkPending.length}건</b></div>
            <div class="uxi-link-bar-list">${linkPending.map(ib => `
              <div class="uxi-link-bar-item" data-link-item="${esc(ib.id || ib.ref_id)}">
                <div class="uxi-link-bar-copy">
                  <div class="uxi-link-bar-title">${esc(ib.title || '통과가 왔는데 이 할일의 것인지 확실하지 않아요')}</div>
                  ${renderLinkUnconfirmedMetaHtml(ib)}
                </div>
                ${renderLinkUnconfirmedActionsHtml(ib, ib.title)}
              </div>`).join('')}
            </div>
          </div>`);
        }
        if (linkConflicts.length) {
          bars.push(`<div class="uxi-link-bar uxi-link-bar-warn" role="region" aria-label="fork_id 충돌 경고">
            <div class="uxi-link-bar-head">fork_id 충돌 경고 <b class="tabular-nums">${linkConflicts.length}건</b></div>
            <div class="uxi-link-bar-list">${linkConflicts.map(ib => `
              <div class="uxi-link-bar-item is-readonly">
                <div class="uxi-link-bar-copy">
                  <div class="uxi-link-bar-title">${esc(ib.title || '같은 fork_id가 여러 할일에 적혀 있어요')}</div>
                  ${renderLinkConflictMetaHtml(ib)}
                </div>
              </div>`).join('')}
            </div>
          </div>`);
        }
        if (proposals.length) {
          bars.push(`<div class="uxi-proposal-bar" role="region" aria-label="제안 승인 대기">
            <div class="uxi-proposal-bar-head">제안 승인 대기 <b>${proposals.length}건</b></div>
            <div class="uxi-proposal-bar-list">${proposals.map(ib => `
              <div class="uxi-proposal-bar-item">
                <span class="uxi-proposal-bar-title">${esc(ib.title || ib.ref_id)}</span>
                <button type="button" class="btn xs primary" data-proposal-approve="${esc(ib.ref_id)}">제안 승인</button>
              </div>`).join('')}
            </div>
          </div>`);
        }
        return bars.join('');
      })() : ''}
      ${bodyHtml}
    `;

    el.querySelectorAll('#threadModeSwitch button, .mob-thread-seg button').forEach(b => b.addEventListener('click', async () => {
      const nextMode = b.dataset.thmode;
      const changed = state.threadViewMode !== nextMode;
      state.threadViewMode = nextMode;
      triggerMobHaptic();
      if (state.threadViewMode === 'room' && state.activeThreadId) {
        await ensureThreadDetail(state.activeThreadId);
      }
      renderThreadsView(el);
      if (changed) el.scrollTop = 0;
    }));
    // MOB3-R04-2: 유형 필터 스트립 토글 (기본 접힘) / MOB3-R04-1: [선택] 토글을 상단 툴바로 인라인 통합
    el.querySelector('#btnMobThrFilter')?.addEventListener('click', () => {
      state._mobKindStripOpen = !(state._mobKindStripOpen || (state.roomKindFilter || 'all') !== 'all');
      triggerMobHaptic();
      renderThreadsView(el);
      if (state._mobKindStripOpen) {
        requestAnimationFrame(() => el.querySelector('#roomKindStrip')?.scrollIntoView({ block: 'nearest', behavior: 'smooth' }));
      }
    });
    el.querySelector('#btnMobThrBulk')?.addEventListener('click', e => {
      e.stopPropagation();
      triggerMobHaptic();
      el.querySelector('#btnToggleBulkThreads')?.click();
    });
    el.querySelectorAll('[data-mob-quad-tab]').forEach(b => b.addEventListener('click', () => {
      state.mobQuadTab = b.dataset.mobQuadTab;
      triggerMobHaptic();
      renderThreadsView(el);
    }));
    el.querySelectorAll('[data-mob-lane-jump]').forEach(b => b.addEventListener('click', () => {
      const k = b.dataset.mobLaneJump;
      el.querySelectorAll('[data-mob-lane-jump]').forEach(x => x.classList.toggle('active', x === b));
      const col = el.querySelector(`.decision-lane[data-lane-col="${k}"]`);
      if (col) col.scrollIntoView({ behavior: 'smooth', inline: 'center', block: 'nearest' });
      triggerMobHaptic();
    }));
    el.querySelector('#btnAddThread')?.addEventListener('click', openAddThreadModal);
    el.querySelector('#btnRailNewChannel')?.addEventListener('click', openAddThreadModal);
    el.querySelector('#btnEmptyNewChannel')?.addEventListener('click', openAddThreadModal);

    // 4-레인 / 2×2 / 표 클릭 → 채널 회의실 및 인스펙터 열기
    el.querySelectorAll('[data-dec-uid]').forEach(node => node.addEventListener('click', async () => {
      const it = items.find(x => x.uid === node.dataset.decUid);
      if (!it) return;
      if (it.kind === 'thread') {
        state.activeThreadId = it.refId;
        state.threadViewMode = 'room';
        await ensureThreadDetail(it.refId);
        if (isMobileViewport()) {
          state.mobRoomPane = 'detail';
          MobLayerStack.pushLayer('room-detail', () => {
            state.mobRoomPane = 'list';
            MobLayerStack.popLayer('room-detail');
            if (state.tab === 'threads') renderThreadsView(document.getElementById('mainView'));
          });
        } else {
          await openThreadInspector(it.refId);
        }
      } else if (['blocked_task', 'merge_pr', 'check_task', 'unattributed_check', 'task_proposal', 'member_check', 'stalled_assignment', 'link_unconfirmed', 'link_conflict'].includes(it.kind)) {
        const t = state.tasks.find(x => x.task_id === it.refId);
        if (t) await openTaskInspector(t);
        const relThr = state.threads.find(x => x.task_id === it.refId);
        if (relThr) {
          state.activeThreadId = relThr.thread_id;
          state.threadViewMode = 'room';
          await ensureThreadDetail(relThr.thread_id);
        }
      } else if (it.kind === 'area_approval') {
        const a = state.areas.find(x => x.area_id === it.refId);
        if (a) openAreaInspector(a);
      }
      renderThreadsView(el);
    }));

    // TEAM-03: 작업 제안 승인 (카드 인라인 액션 → POST /api/tasks/<id>/approve-proposal)
    el.querySelectorAll('[data-proposal-approve]').forEach(btn => btn.addEventListener('click', async e => {
      e.stopPropagation();
      const tid = btn.dataset.proposalApprove;
      if (!tid) return;
      btn.disabled = true;
      try {
        await api(`/api/tasks/${encodeURIComponent(tid)}/approve-proposal`, { method: 'POST', body: JSON.stringify({}) });
        toast(`${fmtHumanId(tid, 'task')} 작업 제안을 승인했습니다.`, 'ok');
        await refreshAll();
      } catch (err) { toast(err.message, 'err'); btn.disabled = false; }
    }));

    // 증거 연결 확인·제외 (POST /api/tasks/{task_id}/evidence/{evidence_id}/confirm-link | dismiss-link)
    const handleLinkAction = async (btn, isConfirm) => {
      const taskId = btn.dataset.taskId || '';
      const evidenceId = btn.dataset.evidenceId || '';
      const host = btn.closest('.uxi-link-bar-item, .thread-card, td, tr') || btn.parentElement;
      const errEl = host ? host.querySelector('.hm-row-err') : null;
      const siblingBtns = host ? Array.from(host.querySelectorAll('[data-link-confirm], [data-link-dismiss]')) : [btn];
      if (errEl) {
        errEl.textContent = '';
        errEl.hidden = true;
      }
      if (!taskId || !evidenceId) {
        const msg = '할일 ID 또는 증거 ID가 없습니다.';
        if (errEl) { errEl.textContent = msg; errEl.hidden = false; }
        toast(msg, 'err');
        return;
      }
      siblingBtns.forEach(b => { b.disabled = true; });
      const endpoint = isConfirm ? 'confirm-link' : 'dismiss-link';
      try {
        await api(`/api/tasks/${encodeURIComponent(taskId)}/evidence/${encodeURIComponent(evidenceId)}/${endpoint}`, {
          method: 'POST',
          body: JSON.stringify({}),
        });
        toast(isConfirm ? '이 할일의 통과로 연결을 확인했어요.' : '연결 후보를 제외했어요.', 'ok');
        await refreshAll();
      } catch (err) {
        const msg = (err && err.message) ? err.message : '처리에 실패했어요. 잠시 후 다시 시도해 주세요.';
        if (errEl) { errEl.textContent = msg; errEl.hidden = false; }
        toast(msg, 'err');
        siblingBtns.forEach(b => { b.disabled = false; });
      }
    };
    el.querySelectorAll('[data-link-confirm]').forEach(btn => btn.addEventListener('click', e => {
      e.stopPropagation();
      handleLinkAction(btn, true);
    }));
    el.querySelectorAll('[data-link-dismiss]').forEach(btn => btn.addEventListener('click', e => {
      e.stopPropagation();
      handleLinkAction(btn, false);
    }));
    el.querySelectorAll('[data-link-jump-task]').forEach(btn => btn.addEventListener('click', async e => {
      e.stopPropagation();
      const tid = btn.dataset.linkJumpTask || '';
      const t = (state.tasks || []).find(x => x && x.task_id === tid);
      if (t) await openTaskInspector(t);
      else toast(`할일 ${tid}를 현재 프로젝트에서 찾을 수 없습니다.`, 'info');
    }));

    // 회의실 이벤트 바인딩
    if (state.threadViewMode === 'room') {
      el.querySelectorAll('[data-room-cat]').forEach(b => b.addEventListener('click', () => {
        state.roomCategory = b.dataset.roomCat;
        renderThreadsView(el);
      }));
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
          await api(`/api/threads/${encodeURIComponent(tid)}/resolve`, {
            method: 'POST',
            body: JSON.stringify({ resolution: '모바일 대표(PM) 승인 확정', decided_by: 'human' })
          });
          await ensureThreadDetail(tid, true);
          toast('승인 및 ADR 확정되었습니다.', 'ok');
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
        if (!resTxt) return toast('ADR 결론 내용을 입력하세요.', 'err');
        const followup = Boolean(el.querySelector('#roomAdrFollowup')?.checked);
        const thr = state.threads.find(x => x.thread_id === state.activeThreadId);
        try {
          await api(`/api/threads/${encodeURIComponent(state.activeThreadId)}/resolve`, {
            method: 'POST',
            body: JSON.stringify({
              resolution: resTxt,
              decided_by: 'human',
              create_followup_task: followup,
              followup_title: thr ? `[후속] ${thr.title}` : '[후속] ADR 실행',
              followup_area_id: thr?.area_id || undefined
            })
          });
          state.adrDrawerOpen = false;
          await ensureThreadDetail(state.activeThreadId, true);
          toast('ADR이 확정되어 전 영역에 전파되었습니다.', 'ok');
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
          toast('대표 결단 필요 상태로 전환했습니다.', 'ok');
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
            toast('영역 경계가 승인되었습니다.', 'ok');
          } else if (kind === 'merge_pr' || kind === 'blocked_task') {
            const nextSt = kind === 'merge_pr' ? 'done' : 'running';
            const r = await api(`/api/tasks/${encodeURIComponent(target)}/transition`, { method: 'POST', body: JSON.stringify({ status: nextSt, actor: 'human' }) });
            toast(`${fmtHumanId(target, 'task')} 승인 처리되었습니다 (${nextSt}).`, 'ok', undoToastAction(r?._undoEntryId));
          } else if (kind === 'task_proposal') {
            await api(`/api/tasks/${encodeURIComponent(target)}/approve-proposal`, { method: 'POST', body: JSON.stringify({}) });
            toast(`${fmtHumanId(target, 'task')} 작업 제안을 승인했습니다.`, 'ok');
          } else if (kind === 'member_check') {
            toast('검증 확인을 위해 과제 상세를 엽니다. 주인 컴퓨터에서 증거를 확인해 주세요.', 'info');
            await ensureThreadDetail(state.activeThreadId, true);
            await refreshAll();
            const mt = (state.tasks || []).find(x => x.task_id === target);
            if (mt) await openTaskInspector(mt);
            return;
          } else if (kind === 'thread_resolve') {
            const selectedOpt = el.querySelector('#inlineWaitCard input[name="dbriefOpt"]:checked');
            const payload = selectedOpt
              ? {
                  selected_option_id: selectedOpt.value,
                  selected_option_label: selectedOpt.dataset.optLabel || '',
                  resolution: `[선택 확정] ${selectedOpt.dataset.optLabel || selectedOpt.value}`,
                  decided_by: 'human'
                }
              : { resolution: '대표(PM) 인라인 승인 확정 — 제안안대로 진행', decided_by: 'human' };
            await api(`/api/threads/${encodeURIComponent(target)}/resolve`, {
              method: 'POST',
              body: JSON.stringify(payload)
            });
            toast(selectedOpt ? '선택한 안으로 확정되었습니다.' : '안건이 승인·ADR 확정되었습니다.', 'ok');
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
      el.querySelector('#btnInlineRejectSubmit')?.addEventListener('click', async e => {
        const reason = el.querySelector('#inlineRejectInput')?.value.trim();
        if (!reason) return toast('반려 사유를 입력하세요.', 'err');
        const kind = e.currentTarget.dataset.gateKind;
        const target = e.currentTarget.dataset.gateTarget;
        try {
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
        // WT-02: 결단 브리프가 있으면 상단이 잘리지 않도록 그 카드를 기준으로 스크롤 (offsetParent 무관 rect 델타)
        const scrollRoom = () => {
          const waitCard = streamEl.querySelector('#inlineWaitCard');
          if (waitCard) {
            const delta = waitCard.getBoundingClientRect().top - streamEl.getBoundingClientRect().top + streamEl.scrollTop - 8;
            streamEl.scrollTop = Math.max(0, delta);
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
            <label>수신 피어</label>
            <select id="inspBridgeTo">
              ${peerIds.map(pid => `<option value="${esc(pid)}" ${(filterPeerId === pid || pairPeerId === pid) ? 'selected' : ''}>${esc(pid)}</option>`).join('') || '<option value="a1-coder">a1-coder</option>'}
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
      const toId = document.getElementById('inspBridgeTo')?.value || 'a1-coder';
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
