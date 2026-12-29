
  // =========================================================
  // 뷰 ③ 영역·브랜치 (영역 경계·머지순서 SVG맵 + Git 브랜치 레일 SVG 그래프)
  // =========================================================
  function areaAgents(area) {
    const members = allPeerMembers();
    const ids = new Set();
    members.forEach(m => {
      if (area.owner_host && m.host_id === area.owner_host) ids.add(m.peer_id);
    });
    state.tasks.filter(t => t.area_id === area.area_id && t.assignee_id).forEach(t => ids.add(t.assignee_id));
    if (!ids.size && area.owner_host) ids.add(`${area.owner_host}-coder`);
    return [...ids];
  }

  // ---- UXI-R05 (#57): 영역 카드 · 인스펙터 공용 헬퍼 (모듈 스코프) ----
  const uxiAreaCommits = a => (Array.isArray(a && a.recent_commits) ? a.recent_commits : []).filter(c => c && (c.sha || c.short_sha));
  const isAreaBranchUnsynced = a => uxiAreaCommits(a).length === 0 && (!a || !a.head_sha || String(a.head_sha).startsWith('9c1e4a2'));
  const isAreaViolationThread = t => {
    if (!t || (t.status !== 'needs_human' && t.status !== 'open')) return false;
    if (Number(t.area_violation) === 1 || t.area_violation === true) return true;
    const kind = String(t.kind || '').trim().toLowerCase();
    if (kind === 'area_violation' || kind === 'area-violation') return true;
    const title = String(t.title || '').trim().toLowerCase();
    return title.startsWith('[area-violation]');
  };
  // 커밋 행 (카드 미리보기 · 인스펙터 상세 공용)
  const uxiCommitRowHtml = c => `
      <div class="uxi-commit-row">
        <code class="uxi-sha" data-copy-text="${esc(c.short_sha || String(c.sha || '').slice(0, 7))}" role="button" tabindex="0" title="클릭하여 SHA 복사">${esc(c.short_sha || String(c.sha || '').slice(0, 7))}</code>
        <span class="uxi-cmsg" title="${esc(c.message || '')}">${esc(c.message || '')}</span>
        <span class="uxi-cmeta">${esc(c.author || '')}</span>
      </div>`;
  // 상세 커밋 행 (인스펙터 · SHA 복사 + GitHub 링크 + 상대 시각)
  const uxiCommitDetailRowHtml = c => {
    const ts = c.date ? Date.parse(c.date) : NaN;
    const commitUrl = safeHttpUrl(c.url);
    const commitLink = c.url
      ? (commitUrl
        ? `<a class="uxi-cext" href="${esc(commitUrl)}" target="_blank" rel="noopener noreferrer" title="GitHub에서 커밋 보기" aria-label="GitHub에서 커밋 보기">↗</a>`
        : `<span class="uxi-cext" title="안전하지 않은 외부 커밋 링크는 비활성화됨">↗</span>`)
      : '';
    return `
      <div class="uxi-commit-row uxi-commit-lg">
        <code class="uxi-sha" data-copy-text="${esc(c.short_sha || String(c.sha || '').slice(0, 7))}" role="button" tabindex="0" title="클릭하여 SHA 복사">${esc(c.short_sha || String(c.sha || '').slice(0, 7))}</code>
        <span class="uxi-cmsg" title="${esc(c.message || '')}">${esc(c.message || '')}</span>
        <span class="uxi-cmeta">${esc(c.author || '')} · ${esc(fmtTimeAgo(Number.isFinite(ts) ? ts : null))}</span>
        ${commitLink}
      </div>`;
  };
  // 앞섬/뒤처짐 한글 표현
  const uxiDivergeText = (a, defBranch = 'main') => {
    const ah = Number(a.ahead_by ?? a.ahead_of_main ?? 0);
    const bh = Number(a.behind_by ?? a.behind_main ?? 0);
    if (ah <= 0 && bh <= 0) return isAreaBranchUnsynced(a) ? '동기화 안 됨' : `${defBranch}와 커밋 차이 없음 (동기화됨)`;
    const parts = [];
    if (ah > 0) parts.push(`${defBranch}보다 +${ah} 커밋 앞섬`);
    if (bh > 0) parts.push(`${bh} 뒤처짐`);
    return parts.join(' · ');
  };
  // 담당자 라벨 (owner_host_id → 담당 컴퓨터/사람 이름 매핑)
  const uxiAreaOwnerLabel = a => {
    const hostId = a.owner_host_id || a.owner_host || '';
    const areaTasks = (state.tasks || []).filter(t => t.area_id === a.area_id);
    if (hostId) {
      const asg = areaTasks.find(t => t.assignee_id && (t.assignee_host || '') === hostId);
      if (asg) return resolvePeerDisplayName(asg.assignee_name || asg.assignee_id, asg);
      const m = allPeerMembers().find(x => x.host_id === hostId);
      if (m) return m.display_name || m.peer_id;
      const dev = (state.devices || []).find(d => d && d.host_id === hostId);
      if (dev && dev.display_name) return dev.display_name;
      return /^mcp-[a-f0-9-]+$/i.test(hostId) ? '컴퓨터' : hostId;
    }
    const anyAsg = areaTasks.find(t => t.assignee_id);
    return (anyAsg && resolvePeerDisplayName(anyAsg.assignee_name || anyAsg.assignee_id, anyAsg)) || '맡은 쪽 없음';
  };
  // 한글 상태 요약 라인 (정상/문제)
  const uxiAreaStatusText = a => {
    const violCnt = Number(a.area_violation || 0);
    const problems = [];
    if (!a.approved_by) problems.push('승인 필요');
    if (violCnt > 0) problems.push(`범위 위반 ${violCnt}건`);
    if (problems.length) return { problem: true, txt: `⚠ ${problems.join(' · ')}` };
    const commitCnt = uxiAreaCommits(a).length;
    const prNo = Number(a.open_pr_number || 0);
    if (isAreaBranchUnsynced(a) && prNo <= 0) {
      return { problem: false, unsynced: true, txt: '동기화 안 됨' };
    }
    const parts = ['정상'];
    if (commitCnt > 0) parts.push(`커밋 ${commitCnt}건`);
    if (prNo > 0) parts.push(`PR #${prNo} 열림`);
    return { problem: false, unsynced: false, txt: parts.join(' · ') };
  };

  function computeBaaldaAccess(areas) {
    if (!areas.length) return null;
    const selId = state.baaldaAreaId && areas.some(a => a.area_id === state.baaldaAreaId)
      ? state.baaldaAreaId
      : (state.selected?.type === 'area' && areas.some(a => a.area_id === state.selected.id) ? state.selected.id : areas[0].area_id);
    state.baaldaAreaId = selId;
    const cur = areas.find(a => a.area_id === selId) || areas[0];
    const agents = areaAgents(cur);
    const curOrder = Number(cur.merge_order || 99);
    const editGlobs = parseList(cur.scope_globs);
    const editItems = editGlobs.length ? editGlobs : [`src/${cur.name}/**`];

    const viewAreas = areas.filter(a => {
      if (a.area_id === cur.area_id) return false;
      const ord = Number(a.merge_order || 99);
      const low = String(a.name || '').toLowerCase();
      return ord < curOrder || low === 'shared' || low === 'docs' || low === 'common';
    });
    const viewIds = new Set(viewAreas.map(a => a.area_id));
    const denyAreas = areas.filter(a => a.area_id !== cur.area_id && !viewIds.has(a.area_id));

    const violatedTargets = new Set();
    state.threads.filter(isAreaViolationThread).forEach(t => {
      const rel = parseList(t.related_areas);
      const fromKey = t.area_id || t.area_name;
      if (fromKey === cur.area_id || fromKey === cur.name) {
        rel.forEach(r => violatedTargets.add(r));
      } else if (rel.includes(cur.area_id) || rel.includes(cur.name)) {
        if (fromKey) violatedTargets.add(fromKey);
      }
    });
    const anyViolation = denyAreas.some(a => violatedTargets.has(a.area_id) || violatedTargets.has(a.name) || (a.drift_count || 0) > 0);
    return { cur, agents, editItems, viewAreas, denyAreas, violatedTargets, anyViolation };
  }

  function renderBaaldaSummaryBarHtml(areas, mobPane = 'cards') {
    const info = computeBaaldaAccess(areas);
    if (!info) return '';
    const { cur, editItems, viewAreas, denyAreas, anyViolation } = info;
    return `
      <div class="baalda-summary-bar" data-mob-hidden="${mobPane !== 'baalda' ? '1' : '0'}" style="display:flex;align-items:center;justify-content:space-between;gap:10px;flex-wrap:wrap;padding:8px 12px;border:1px solid var(--border);border-radius:var(--r-card);background:var(--surface-2)">
        <div style="display:flex;align-items:center;gap:7px;flex-wrap:wrap;font-size:11.5px">
          <span style="font-weight:700;color:var(--text)">선택 영역 권한 (${esc(cur.name)}):</span>
          <span class="badge ok">쓰기 ${editItems.length}</span>
          <span class="badge warn">참조 ${viewAreas.length}</span>
          <span class="badge ${anyViolation ? 'danger' : ''}">금지 ${denyAreas.length}</span>
          ${anyViolation ? '<span class="badge danger">⚠ 경계 침범</span>' : ''}
        </div>
        <button type="button" class="btn xs" id="btnOpenBaaldaTab">권한 보드 열기 →</button>
      </div>
    `;
  }

  function renderAreaFilteredEmptyBox() {
    return renderEmptyCoachingBox({
      title: '조건에 맞는 영역이 없어요',
      hint: '선택한 필터나 검색어와 일치하는 영역이 없습니다.',
      ctaAttr: 'data-area-clear-filters="1"',
      ctaLabel: '거르기 풀기',
      guideTab: 'glossary'
    });
  }

  function renderBaaldaAccessBoardHtml(areas, { filtered = false } = {}) {
    const info = computeBaaldaAccess(areas);
    if (!info) return filtered
      ? renderAreaFilteredEmptyBox()
      : renderEmptyCoachingBox({
          title: '등록된 작업 영역(Area)이 없습니다',
          hint: '에이전트별 수정 가능한 경로(glob) 경계를 제안·승인하면 병렬 개발 충돌을 방지할 수 있습니다.',
          ctaAttr: 'data-empty-act="new-area"',
          ctaLabel: '+ 새 영역 제안',
          guideTab: 'glossary'
        });
    const { cur, agents, editItems, viewAreas, denyAreas, violatedTargets, anyViolation } = info;

    const globIcon = g => (String(g).includes('**') || String(g).endsWith('/')) ? icoSvg('folder', 12) : icoSvg('file', 12);

    const mobBaaldaTab = state.mobBaaldaTab || 'edit';
    return `
      <section class="baalda-panel">
        <div class="baalda-head">
          <div style="display:flex;align-items:center;gap:10px;flex-wrap:wrap">
            <span style="font:800 12.5px var(--sans)">영역 접근 권한 보드</span>
            <select class="mob-baalda-area-sel" id="mobBaaldaAreaSel" aria-label="권한 보드 대상 영역 선택">
              ${areas.map(a => `<option value="${esc(a.area_id)}" ${a.area_id === cur.area_id ? 'selected' : ''}>#${a.merge_order || '-'} ${esc(a.name)}</option>`).join('')}
            </select>
            <div class="baalda-tabs" id="baaldaAreaPills">
              ${areas.map(a => `
                <button type="button" class="baalda-area-pill ${a.area_id === cur.area_id ? 'active' : ''}" data-baalda-area="${esc(a.area_id)}">
                  <span>${esc(a.name)}</span>
                  <span style="opacity:.7">#${a.merge_order || '-'}</span>
                </button>
              `).join('')}
            </div>
          </div>
          <div style="display:flex;align-items:center;gap:8px">
            <div class="av-stack">
              ${agents.slice(0, 4).map(pid => agentAvatarHtml(pid, 24, false)).join('')}
              <span class="av-stack-cnt">${esc(cur.name)} · ${agents.length} members</span>
            </div>
          </div>
        </div>
        <div class="mob-baalda-seg" role="tablist" aria-label="권한 수준 전환">
          <button type="button" role="tab" aria-selected="${mobBaaldaTab === 'edit' ? 'true' : 'false'}" class="${mobBaaldaTab === 'edit' ? 'active' : ''}" data-mob-baalda-tab="edit">${icoSvg('edit', 12)} 쓰기 (${editItems.length})</button>
          <button type="button" role="tab" aria-selected="${mobBaaldaTab === 'view' ? 'true' : 'false'}" class="${mobBaaldaTab === 'view' ? 'active' : ''}" data-mob-baalda-tab="view">${icoSvg('eye', 12)} 읽기 (${viewAreas.length})</button>
          <button type="button" role="tab" aria-selected="${mobBaaldaTab === 'deny' ? 'true' : 'false'}" class="${mobBaaldaTab === 'deny' ? 'active' : ''}" data-mob-baalda-tab="deny">${icoSvg('barrier', 12)} 금지 (${denyAreas.length})</button>
        </div>
        <div class="baalda-cols" data-mob-baalda="${esc(mobBaaldaTab)}">
          <div class="baalda-col edit">
            <div class="baalda-col-head">
              <span>${icoSvg('edit', 12)} 쓰기 허용 (Can edit)</span>
              <span class="badge ok">${editItems.length}</span>
            </div>
            ${editItems.map(g => `
              <div class="baalda-item">
                <div class="baalda-path"><span>${globIcon(g)} ${esc(g)}</span><span class="badge ok">RW</span></div>
                <div class="baalda-sub">소유 브랜치: <code>${esc(cur.branch || `area/${cur.name}`)}</code> · ${esc(agents.join(', ') || cur.owner_host || '-')}</div>
              </div>
            `).join('')}
          </div>

          <div class="baalda-col view">
            <div class="baalda-col-head">
              <span>${icoSvg('eye', 12)} 읽기 참조 (Can view)</span>
              <span class="badge warn">${viewAreas.length}</span>
            </div>
            ${viewAreas.length ? viewAreas.map(a => {
              const gs = parseList(a.scope_globs);
              return `
                <div class="baalda-item">
                  <div class="baalda-path"><span>${icoSvg('folder', 12)} ${esc(a.name)} (${esc(gs[0] || `src/${a.name}/**`)})</span><span class="badge warn">RO</span></div>
                  <div class="baalda-sub">상위 의존 영역 · 머지 #${a.merge_order || '-'} · 소유 ${esc(a.owner_host || '-')}</div>
                </div>
              `;
            }).join('') : '<div class="muted" style="font-size:11px;padding:6px">상위 참조 영역 없음 (최상위 기반 영역)</div>'}
          </div>

          <div class="baalda-col deny ${anyViolation ? 'has-viol' : ''}">
            <div class="baalda-col-head">
              <span>${icoSvg('barrier', 12)} 접근 금지 (No access)</span>
              <span class="badge ${anyViolation ? 'danger' : ''}">${denyAreas.length}</span>
            </div>
            ${denyAreas.length ? denyAreas.map(a => {
              const gs = parseList(a.scope_globs);
              const isViol = violatedTargets.has(a.area_id) || violatedTargets.has(a.name);
              return `
                <div class="baalda-item ${isViol ? 'viol' : ''}">
                  <div class="baalda-path">
                    <span>${icoSvg('lock', 12)} ${esc(a.name)} (${esc(gs[0] || `src/${a.name}/**`)})</span>
                    ${isViol ? '<span class="badge danger">⚠ area_violation</span>' : '<span class="badge">DENY</span>'}
                  </div>
                  <div class="baalda-sub">${isViol ? '경계 침범 감지됨 — 대표 승인 또는 PR 분리 필요' : `보호 영역 · 수정 시 area_violation 경고 발생`}</div>
                </div>
              `;
            }).join('') : '<div class="muted" style="font-size:11px;padding:6px">차단된 보호 영역 없음</div>'}
          </div>
        </div>
      </section>
    `;
  }

  function renderAreasView(el) {
    state.areaFilter = state.areaFilter || 'all';
    state.areaSortKey = state.areaSortKey || 'order';
    state.areaSortDir = state.areaSortDir || 1;

    const allAreas = [...state.areas]
      .filter(a => matchSearch(a.name, a.area_id, a.branch, a.owner_host));
    const hasAreaFilter = (state.areaFilter && state.areaFilter !== 'all') || Boolean(String(state.search || '').trim());
    const cntAll = allAreas.length;
    const cntPending = allAreas.filter(a => !a.approved_by).length;
    const cntDrift = allAreas.filter(isAreaCommitLate).length;
    const cntApproved = allAreas.filter(a => Boolean(a.approved_by)).length;

    // ---- UXI-R05 (#57): 문제 우선 정렬 (미승인·범위 위반 → PR 열림 → 정상) ----
    const areaProblemRank = a => {
      if (!a.approved_by || Number(a.area_violation || 0) > 0) return 0;
      if (Number(a.open_pr_number || 0) > 0 || (state.tasks || []).some(x => x.area_id === a.area_id && x.pr_number)) return 1;
      return 2;
    };
    const areas = allAreas
      .filter(a => {
        if (state.areaFilter === 'pending') return !a.approved_by;
        if (state.areaFilter === 'drift') return isAreaCommitLate(a);
        if (state.areaFilter === 'approved') return Boolean(a.approved_by);
        return true;
      })
      .sort((a, b) => {
        const rankDiff = areaProblemRank(a) - areaProblemRank(b);
        if (rankDiff !== 0) return rankDiff;
        const dir = state.areaSortDir;
        if (state.areaSortKey === 'name') return dir * String(a.name || '').localeCompare(String(b.name || ''));
        if (state.areaSortKey === 'drift') return dir * ((Number(isAreaCommitLate(b)) - Number(isAreaCommitLate(a))) || ((b.drift_count || 0) - (a.drift_count || 0)));
        if (state.areaSortKey === 'approved') return dir * (Number(Boolean(b.approved_by)) - Number(Boolean(a.approved_by)));
        return dir * (Number(a.merge_order || 99) - Number(b.merge_order || 99));
      });
    const pid = activeProjectIdFallback();
    const proj = state.projects.find(p => p.project_id === pid);
    const defBranch = proj ? proj.default_branch : 'main';

    const violationThreads = state.threads.filter(isAreaViolationThread);
    const driftAreas = allAreas.filter(isAreaCommitLate);

    const globChipHtml = g => {
      const s = String(g || '*');
      const cls = s.includes('crates/') || s.endsWith('.rs') ? 'g-rust' : s.includes('web/') || s.endsWith('.html') ? 'g-web' : s.includes('docs/') || s.endsWith('.md') ? 'g-docs' : '';
      return `<button type="button" class="glob-chip ${cls}" data-copy-text="${esc(s)}" title="클릭하여 글롭 패턴 복사">${esc(s)}</button>`;
    };
    const divergeBarHtml = (a, opts = {}) => {
      const ah = Number(a.ahead_by ?? a.ahead_of_main ?? 0);
      const bh = Number(a.behind_by ?? a.behind_main ?? 0);
      const isEmptyDiff = ah + bh === 0;
      const tot = Math.max(1, ah + bh);
      const ahPct = ah ? Math.max(12, Math.round((ah / tot) * 100)) : 0;
      const bhPct = bh ? Math.max(12, Math.round((bh / tot) * 100)) : 0;
      return `<div class="diverge-bar${opts.markEmpty && isEmptyDiff ? ' diverge-empty' : ''}"><span style="color:var(--emerald)">+${ah}</span><div class="diverge-track">${ahPct ? `<span class="diverge-ahead" style="width:${ahPct}%"></span>` : ''}${bhPct ? `<span class="diverge-behind" style="width:${bhPct}%"></span>` : ''}</div><span style="color:${bh > 0 ? 'var(--amber)' : 'var(--muted)'}">-${bh}</span></div>`;
    };

    const mobAlertCnt = violationThreads.length + driftAreas.length;
    const calloutsHtml = `
      ${(cntPending > 0 || mobAlertCnt > 0) ? `
        <div class="mob-alert-strip mob-area-alert ${mobAlertCnt > 0 ? 'is-danger' : 'is-warn'}" role="status">
          <span class="mob-area-alert-txt">${cntPending > 0 ? `⏳ 미승인 ${cntPending}` : ''}${cntPending > 0 && mobAlertCnt > 0 ? ' · ' : ''}${mobAlertCnt > 0 ? `⚠ 위반 ${mobAlertCnt}` : ''}</span>
          ${cntPending > 0
            ? `<button type="button" class="btn xs ${state.areaFilter === 'pending' ? 'primary' : 'amber'}" data-area-filter="${state.areaFilter === 'pending' ? 'all' : 'pending'}">${state.areaFilter === 'pending' ? '전체' : '보기'}</button>`
            : (violationThreads[0] ? `<button type="button" class="btn xs danger" data-jump-thread="${esc(violationThreads[0].thread_id)}">보기</button>` : `<button type="button" class="btn xs danger" data-area-filter="drift">보기</button>`)}
        </div>` : ''}
      ${(cntPending > 0 || violationThreads.length > 0 || driftAreas.length > 0) ? `
        <div class="area-callout ${(violationThreads.length > 0 || driftAreas.length > 0) ? 'danger' : 'warn'}" role="${(violationThreads.length > 0 || driftAreas.length > 0) ? 'alert' : 'status'}">
          <span><b>확인할 일</b> — ${[
            cntPending > 0 ? `확인 대기 ${cntPending}건` : '',
            violationThreads.length > 0 ? `경계 침범 ${violationThreads.length}건` : '',
            driftAreas.length > 0 ? `커밋 늦음 ${driftAreas.length}곳` : ''
          ].filter(Boolean).join(' · ')}</span>
          <div style="display:flex;gap:5px;flex-wrap:wrap">
            ${cntPending > 0 ? `<button type="button" class="btn xs amber" data-area-filter="pending">확인 대기 보기</button>` : ''}
            ${violationThreads[0] ? `<button type="button" class="btn xs danger" data-jump-thread="${esc(violationThreads[0].thread_id)}">침범 확인</button>` : ''}
            ${driftAreas[0] ? `<button type="button" class="btn xs danger-outline" data-rebase-area="${esc(driftAreas[0].area_id)}" data-rebase-name="${esc(driftAreas[0].name)}">리베이스 할일</button>` : ''}
          </div>
        </div>` : ''}
      <div class="pf-filter-bar area-filter-bar">
        <div class="pf-pills mob-scroll-strip" role="group" aria-label="영역 상태 거르기">
          <button type="button" class="pf-pill ${state.areaFilter === 'all' ? 'active' : ''}" data-area-filter="all">전체 <span class="cnt tabular-nums">${cntAll}</span></button>
          <button type="button" class="pf-pill ${state.areaFilter === 'pending' ? 'active' : ''}" data-area-filter="pending">확인 대기 <span class="cnt tabular-nums">${cntPending}</span></button>
          <button type="button" class="pf-pill ${state.areaFilter === 'drift' ? 'active' : ''}" data-area-filter="drift">커밋 늦음 <span class="cnt tabular-nums">${cntDrift}</span></button>
          <button type="button" class="pf-pill ${state.areaFilter === 'approved' ? 'active' : ''}" data-area-filter="approved">승인 <span class="cnt tabular-nums">${cntApproved}</span></button>
        </div>
        <span class="mono muted mob-hide-kbd" style="font-size:10.5px">카드 호버: 머지 체인 강조 · ↑/↓ 키보드 탐색</span>
      </div>
    `;

    const mobPane = state.areaViewMode === 'baalda' ? 'baalda' : (state.mobAreaPane || 'cards');
    const modeSwitchHtml = `
      <div class="seg-pill" id="areaModeSwitch">
        <button type="button" data-amode="map" class="${state.areaViewMode === 'map' ? 'active' : ''}">영역·브랜치 맵 (기본)</button>
        <button type="button" data-amode="baalda" class="${state.areaViewMode === 'baalda' ? 'active' : ''}">영역 권한 보드</button>
        <button type="button" data-amode="table" class="${state.areaViewMode === 'table' ? 'active' : ''}">표 보기</button>
      </div>
      <div class="mob-area-seg" role="tablist" aria-label="모바일 영역 보기 전환">
        <button type="button" role="tab" aria-selected="${mobPane === 'cards' ? 'true' : 'false'}" class="${mobPane === 'cards' ? 'active' : ''}" data-mob-area-pane="cards">영역 카드</button>
        <button type="button" role="tab" aria-selected="${mobPane === 'git' ? 'true' : 'false'}" class="${mobPane === 'git' ? 'active' : ''}" data-mob-area-pane="git">Git 그래프</button>
        <button type="button" role="tab" aria-selected="${mobPane === 'baalda' ? 'true' : 'false'}" class="${mobPane === 'baalda' ? 'active' : ''}" data-mob-area-pane="baalda">권한 매트릭스</button>
      </div>
    `;

    if (state.areaViewMode === 'baalda') {
      el.innerHTML = `
        ${renderAllViewBackBarHtml('영역 모두 보기')}
        <div class="toolbar area-toolbar">
          <div class="toolbar-left">
            ${modeSwitchHtml}
            <h2 class="sec-title">영역 접근 경계 보드 (${areas.length})</h2>
          </div>
          <div class="toolbar-right">
            <button class="btn sm" id="btnSyncGh">↻ GitHub 동기화</button>
            <button class="btn sm primary" id="btnAddArea">+ 영역 제안</button>
          </div>
        </div>
        ${calloutsHtml}
        ${renderBaaldaAccessBoardHtml(areas, { filtered: hasAreaFilter })}
      `;
      bindAreasEvents(el);
      return;
    }

    if (state.areaViewMode === 'table') {
      const sortArrow = k => state.areaSortKey === k ? (state.areaSortDir > 0 ? ' ▲' : ' ▼') : '';
      el.innerHTML = `
        ${renderAllViewBackBarHtml('영역 모두 보기')}
        <div class="toolbar">
          <div class="toolbar-left">
            ${modeSwitchHtml}
            <h2 class="sec-title">영역 · 브랜치 (${areas.length})</h2>
          </div>
          <div class="toolbar-right">
            <button class="btn sm" id="btnSyncGh">↻ GitHub 동기화</button>
            <button class="btn sm primary" id="btnAddArea">+ 영역 제안</button>
          </div>
        </div>
        ${calloutsHtml}
        <div class="tbl-wrap">
          <table>
            <thead><tr>
              <th><button type="button" class="sort-th-btn" data-area-sort="order">순서${sortArrow('order')}</button></th>
              <th><button type="button" class="sort-th-btn" data-area-sort="name">영역${sortArrow('name')}</button></th>
              <th>브랜치</th><th>담당 컴퓨터</th><th>수정 허용 범위</th><th>커밋 차이</th>
              <th><button type="button" class="sort-th-btn" data-area-sort="drift">커밋 늦음${sortArrow('drift')}</button></th>
              <th><button type="button" class="sort-th-btn" data-area-sort="approved">승인${sortArrow('approved')}</button></th>
              <th>조작</th>
            </tr></thead>
            <tbody>
              ${areas.length ? areas.map(a => {
                const globs = parseList(a.scope_globs);
                const approved = Boolean(a.approved_by);
                return `
                  <tr data-area-card="${esc(a.area_id)}" data-area-row="${esc(a.area_id)}" style="cursor:pointer">
                    <td class="mono num">#${a.merge_order || '-'}</td>
                    <td><b>${esc(a.name)}</b></td>
                    <td class="mono">${esc(a.branch)} <button type="button" class="btn xs ghost" data-copy-text="${esc(a.branch || '')}" title="브랜치명 복사" aria-label="브랜치명 복사">⧉</button></td>
                    <td class="mono">${esc(a.owner_host || '-')}</td>
                    <td><div style="display:flex;gap:3px;flex-wrap:wrap">${(globs.length ? globs : ['*']).map(globChipHtml).join('')}</div></td>
                    <td style="min-width:120px">${divergeBarHtml(a)}</td>
                    <td class="num"><span class="badge ${isAreaCommitLate(a) ? 'danger' : 'ok'}">${(a.drift_count || 0) > 0 ? a.drift_count : (isAreaCommitLate(a) ? '늦음' : 0)}</span></td>
                    <td><span class="badge ${approved ? 'ok' : 'warn'}">${approved ? '승인됨' : '확인 대기'}</span></td>
                    <td>${!approved ? `<button class="btn xs emerald" data-approve-area="${esc(a.area_id)}">승인</button>` : ''}</td>
                  </tr>
                `;
              }).join('') : `<tr><td colspan="9">${hasAreaFilter ? renderAreaFilteredEmptyBox() : renderEmptyCoachingBox({
                title: '표시할 작업 영역(Area)이 없습니다',
                hint: '새 영역 경계를 제안하거나 상태 필터를 전체로 전환하세요.',
                ctaAttr: 'data-empty-act="new-area"',
                ctaLabel: '+ 새 영역 제안',
                guideTab: 'glossary'
              })}</td></tr>`}
            </tbody>
          </table>
        </div>
      `;
      bindAreasEvents(el);
      return;
    }

    // 1. 상단 SVG: 영역 경계 & 머지 순서 맵 (에이전트 아바타 필 포함)
    // OPS-01: 카드 폭 160→196 (mapW는 cardW 기반 자동 산출) — 텍스트 겹침·잘림 여유 확보
    const cardW = 196, cardH = 122, gapX = 20, padX = 16, topY = 58;
    const mapW = Math.max(360, padX * 2 + Math.max(1, areas.length) * cardW + Math.max(0, areas.length - 1) * gapX);
    const mapH = 206;
    const areaMapKey = `${activeProjectIdFallback() || 'all'}:${mapW}x${mapH}:${areas.length}`;
    const areaCoords = new Map();
    areas.forEach((a, i) => {
      const x = padX + i * (cardW + gapX);
      areaCoords.set(a.area_id, { x, y: topY, cx: x + cardW / 2, cy: topY + cardH / 2, a });
      areaCoords.set(a.name, { x, y: topY, cx: x + cardW / 2, cy: topY + cardH / 2, a });
    });

    const mergeArrowsSvg = areas.slice(0, -1).map((a, i) => {
      const c1 = areaCoords.get(a.area_id);
      const c2 = areaCoords.get(areas[i + 1].area_id);
      if (!c1 || !c2) return '';
      const x1 = c1.x + cardW + 2;
      const x2 = c2.x - 4;
      const y = c1.cy;
      return `<line x1="${x1}" y1="${y}" x2="${x2}" y2="${y}" stroke="var(--cyan)" stroke-width="2" marker-end="url(#areaMergeArr)"/>`;
    }).join('');

    // 경계 위반(area_violation) 빨간 점선 아크 계산
    const violationArcs = [];
    state.threads.filter(isAreaViolationThread).forEach(t => {
      const rel = parseList(t.related_areas);
      const fromKey = t.area_id || t.area_name;
      const toKey = rel.find(r => r !== fromKey);
      const cFrom = areaCoords.get(fromKey);
      const cTo = areaCoords.get(toKey);
      if (cFrom && cTo && cFrom !== cTo) {
        const midX = (cFrom.cx + cTo.cx) / 2;
        const arcY = 8;
        violationArcs.push(`
          <path d="M ${cFrom.cx} ${topY - 3} Q ${midX} ${arcY} ${cTo.cx} ${topY - 3}" fill="none" stroke="var(--red)" stroke-width="2" stroke-dasharray="5 4" marker-end="url(#areaWarnArr)"/>
          <rect x="${midX - 66}" y="4" width="132" height="18" rx="9" fill="var(--red-bg)" stroke="var(--red-bd)"/>
          <text x="${midX}" y="16" text-anchor="middle" font-size="11" font-weight="700" fill="var(--red)">경계 침범 (${esc(fromKey)}→${esc(toKey)})</text>
        `);
      }
    });

    const areaNodesSvg = areas.map(a => {
      const c = areaCoords.get(a.area_id);
      const globs = parseList(a.scope_globs);
      const globTxt = (globs[0] || '*').slice(0, 22);
      const areaTasks = state.tasks.filter(t => t.area_id === a.area_id);
      const activeCnt = areaTasks.filter(t => t.status !== 'done' && t.status !== 'human_closed' && t.status !== 'cancelled').length;
      const approved = Boolean(a.approved_by);
      const isSel = (state.selected?.type === 'area' && state.selected?.id === a.area_id) || state.baaldaAreaId === a.area_id;
      const hasDrift = isAreaCommitLate(a);
      const strokeCol = isSel ? 'var(--charcoal)' : hasDrift ? 'var(--red)' : approved ? 'var(--emerald)' : 'var(--amber)';
      // OPS-01: 머지 순서 값 최대 11자(초과 시 …) — 영역명(y+46) 우측 배치 시 a.name과 겹치지 않도록 안전 상한
      const moRaw = String(a.merge_order || '-');
      const mergeOrderTxt = moRaw.length > 11 ? moRaw.slice(0, 10) + '…' : moRaw;
      // OPS-01: 196px 카드에 맞춰 에이전트 필을 최대 2개(pid 9자)까지 읽기 쉽게 노출, 초과분은 +N 배지로 요약
      const areaAgentsAll = areaAgents(a);
      const agentOverflow = Math.max(0, areaAgentsAll.length - 2);
      const agents = areaAgentsAll.slice(0, 2);
      const pillW = agentOverflow > 0 ? 76 : 86;
      const agentPillsSvg = agents.map((pid, idx) => {
        const pCol = peerColor(pid);
        const px = c.x + 10 + idx * (pillW + 2);
        const py = c.y + 92;
        return `
          <rect x="${px}" y="${py}" width="${pillW}" height="19" rx="6" fill="${pCol.soft}" stroke="${pCol.bd}"/>
          <rect x="${px + 3}" y="${py + 3}" width="13" height="13" rx="3.5" fill="${pCol.bg}"/>
          <text x="${px + 9.5}" y="${py + 12.5}" text-anchor="middle" font-size="7" font-weight="800" font-family="monospace" fill="#ffffff">${esc(peerInitials(pid))}</text>
          <text x="${px + 18}" y="${py + 12.5}" font-size="8.5" font-weight="700" font-family="monospace" fill="var(--text)">${esc(pid.slice(0, 9))}</text>
        `;
      }).join('') + (agentOverflow > 0 ? `
          <rect x="${c.x + 10 + 2 * (pillW + 2)}" y="${c.y + 92}" width="18" height="19" rx="6" fill="var(--surface-3)" stroke="var(--border)"/>
          <text x="${c.x + 19 + 2 * (pillW + 2)}" y="${c.y + 104.5}" text-anchor="middle" font-size="8.5" font-weight="700" font-family="monospace" fill="var(--soft)">+${agentOverflow}</text>
      ` : '');

      return `
        <g class="svg-node-card" data-area-card="${esc(a.area_id)}">
          <rect x="${c.x}" y="${c.y}" width="${cardW}" height="${cardH}" rx="11" fill="var(--surface-2)" stroke="${strokeCol}" stroke-width="${isSel ? 2.2 : 1.5}"/>
          <rect x="${c.x + 8}" y="${c.y + 10}" width="80" height="18" rx="9" fill="var(--surface-3)" stroke="var(--border)"/>
          <text x="${c.x + 14}" y="${c.y + 22}" font-size="11" font-weight="700" font-family="monospace" fill="var(--text)">${esc((a.branch || `area/${a.name}`).slice(0, 12))}</text>
          <rect x="${c.x + cardW - 56}" y="${c.y + 10}" width="48" height="18" rx="9" fill="${approved ? 'var(--emerald-bg)' : 'var(--amber-bg)'}" stroke="${approved ? 'var(--emerald-bd)' : 'var(--amber-bd)'}"/>
          <text x="${c.x + cardW - 32}" y="${c.y + 22}" text-anchor="middle" font-size="10.5" font-weight="700" fill="${approved ? 'var(--emerald-dark)' : 'var(--amber)'}">${approved ? '승인됨' : '확인 대기'}</text>
          <text x="${c.x + 10}" y="${c.y + 46}" font-size="13" font-weight="800" fill="var(--text)">${esc(a.name)}</text>
          <text x="${c.x + cardW - 10}" y="${c.y + 46}" text-anchor="end" font-size="11" font-weight="700" fill="${hasDrift ? 'var(--red)' : 'var(--emerald-dark)'}">${hasDrift ? ((a.drift_count || 0) > 0 ? `커밋 늦음 ${a.drift_count}` : '커밋 늦음') : `머지 #${esc(mergeOrderTxt)}`}</text>
          <text x="${c.x + 10}" y="${c.y + 62}" font-size="11" font-family="monospace" fill="var(--soft)">${esc(globTxt)}</text>
          <text x="${c.x + 10}" y="${c.y + 78}" font-size="11" font-family="monospace" fill="var(--muted)">활성 ${activeCnt}건 · +${a.ahead_of_main || 0}/-${a.behind_main || 0}</text>
          ${!approved ? `
            <g data-approve-area="${esc(a.area_id)}" style="cursor:pointer">
              <rect x="${c.x + 10}" y="${c.y + 92}" width="${cardW - 20}" height="20" rx="6" fill="var(--emerald)"/>
              <text x="${c.cx}" y="${c.y + 105}" text-anchor="middle" font-size="11" font-weight="700" fill="#ffffff">1클릭 영역 승인</text>
            </g>
          ` : agentPillsSvg}
        </g>
      `;
    }).join('');

    // 2. 하단 SVG: Git 브랜치 레일 그래프
    const railColors = isDarkTheme()
      ? ['#22d3ee', '#a78bfa', '#34d399', '#fbbf24', '#818cf8']
      : ['#0891b2', '#7c3aed', '#10b981', '#d97706', '#4f46e5'];
    const rails = [{ kind: 'main', label: defBranch, color: 'var(--charcoal)', y: 34 }];
    areas.forEach((a, idx) => {
      const col = railColors[idx % railColors.length];
      rails.push({ kind: 'area', area: a, label: a.branch || `area/${a.name}`, color: col, y: rails.length * 46 + 34 });
      const areaTasks = state.tasks.filter(t => t.area_id === a.area_id && (t.pr_number || t.merge_sha || t.merged_sha) && displayTaskBranch(t));
      areaTasks.forEach(t => {
        rails.push({ kind: 'task', task: t, parentIdx: rails.length - 1, label: displayTaskBranch(t), color: col, y: rails.length * 46 + 34 });
      });
    });

    const graphW = 820;
    const graphH = Math.max(220, rails.length * 46 + 36);
    const trunkEndX = graphW - 24;
    const gitGraphKey = `${activeProjectIdFallback() || 'all'}:${graphW}x${graphH}:${rails.length}`;

    const gitSvgContent = rails.map((r, rIdx) => {
      if (r.kind === 'main') {
        const commits = [160, 320, 520, 740];
        return `
          <line x1="140" y1="${r.y}" x2="${trunkEndX}" y2="${r.y}" stroke="var(--border-2)" stroke-width="3"/>
          <rect x="12" y="${r.y - 11}" width="116" height="22" rx="6" fill="var(--charcoal)"/>
          <text x="70" y="${r.y + 4}" text-anchor="middle" font-size="10.5" font-weight="700" font-family="monospace" fill="var(--charcoal-text)">${esc(r.label)}</text>
          ${commits.map(cx => `<circle cx="${cx}" cy="${r.y}" r="5" fill="var(--surface)" stroke="var(--text)" stroke-width="2.2"/>`).join('')}
        `;
      }
      if (r.kind === 'area') {
        const a = r.area;
        const splitX = 180 + (rIdx % 4) * 35;
        const nodeX = splitX + 140;
        const endX = 620;
        const behind = Number(a.behind_main || 0);
        const ahead = Number(a.ahead_of_main || 0);
        const branchUnsynced = isAreaBranchUnsynced(a);
        const ciRaw = String(a.ci_status != null ? a.ci_status : '').trim().toLowerCase();
        const ciFail = ciRaw === 'failing';
        const ciPending = ciRaw === 'pending';
        const ciPass = ciRaw === 'passing' || ciRaw === 'passed' || ciRaw === 'success';
        const ciColor = ciFail ? 'var(--red)' : (ciPending ? 'var(--amber)' : (ciPass ? 'var(--emerald)' : 'var(--muted)'));
        const ciLabel = ciFail ? 'CI 실패' : (ciPending ? 'CI 대기' : (ciPass ? 'CI 통과' : 'CI 기록 없음'));
        const syncFill = behind > 0 ? 'var(--amber-bg)' : (branchUnsynced ? 'var(--surface-3)' : 'var(--emerald-bg)');
        const syncStroke = behind > 0 ? 'var(--amber-bd)' : (branchUnsynced ? 'var(--border)' : 'var(--emerald-bd)');
        const syncTextCol = behind > 0 ? 'var(--amber)' : (branchUnsynced ? 'var(--muted)' : 'var(--emerald-dark)');
        const syncLabel = behind > 0 ? `뒤처짐 ${behind}` : (branchUnsynced ? '동기화 안 됨' : `+${ahead} 동기화`);
        return `
          <path d="M ${splitX} 34 C ${splitX + 20} 34, ${splitX} ${r.y}, ${splitX + 28} ${r.y} L ${endX} ${r.y}" fill="none" stroke="${r.color}" stroke-width="2.2"/>
          <g class="svg-node-card" data-area-card="${esc(a.area_id)}">
            <rect x="12" y="${r.y - 10}" width="116" height="20" rx="6" fill="var(--surface-2)" stroke="${r.color}" stroke-width="1.2"/>
            <text x="70" y="${r.y + 3}" text-anchor="middle" font-size="9.5" font-weight="700" font-family="monospace" fill="var(--text)">${esc(r.label)}</text>
            <circle cx="${nodeX}" cy="${r.y}" r="5.5" fill="var(--surface)" stroke="${r.color}" stroke-width="2.5"/>
            <circle cx="${nodeX + 90}" cy="${r.y}" r="5.5" fill="${r.color}" stroke="var(--surface)" stroke-width="1.5"/>
            <rect x="${endX + 10}" y="${r.y - 10}" width="72" height="20" rx="10" fill="${syncFill}" stroke="${syncStroke}"/>
            <text x="${endX + 46}" y="${r.y + 3}" text-anchor="middle" font-size="10.5" font-weight="700" fill="${syncTextCol}">${syncLabel}</text>
            <circle cx="${endX + 96}" cy="${r.y}" r="4.5" fill="${ciColor}" title="CI: ${esc(ciRaw || 'none')}"/>
            <text x="${endX + 106}" y="${r.y + 3}" font-size="10.5" fill="${ciRaw ? 'var(--soft)' : 'var(--muted)'}">${esc(ciLabel)}</text>
          </g>
        `;
      }
      // task feature rail
      const t = r.task;
      const pRail = rails.find(x => x.kind === 'area' && x.area.area_id === t.area_id) || rails[0];
      const splitX = 280;
      const commitX = 430;
      const mergeX = isTaskProgressDoneStatus(t.status) || t.status === 'verified' ? 680 : 540;
      const isDone = isTaskProgressDoneStatus(t.status);
      const titleTxt = (t.title || '').slice(0, 22);
      const titleW = Math.max(60, titleTxt.length * 8.5 + 14);
      return `
        <path d="M ${splitX} ${pRail.y} C ${splitX + 18} ${pRail.y}, ${splitX + 8} ${r.y}, ${splitX + 26} ${r.y} L ${mergeX} ${r.y}" fill="none" stroke="${r.color}" stroke-width="1.6" stroke-dasharray="${isDone ? 'none' : '4 3'}"/>
        ${isDone ? `<path d="M ${mergeX} ${r.y} C ${mergeX + 20} ${r.y}, ${mergeX + 10} 34, ${mergeX + 36} 34" fill="none" stroke="var(--emerald)" stroke-width="1.8" marker-end="url(#gitMergeArr)"/>` : ''}
        <g class="svg-node-card" data-task-jump="${esc(t.task_id)}">
          <rect x="26" y="${r.y - 9}" width="102" height="18" rx="5" fill="var(--surface-2)" stroke="var(--border)"/>
          <text x="77" y="${r.y + 3}" text-anchor="middle" font-size="9" fill="var(--soft)">${esc(truncText(t.title || '할일', 12))} · ${esc(({ running: '하는 중', dispatched: '하는 중', accepted: '하는 중', verifying: '검증 기다림', verified: '확인 대기', blocked: '막힘', done: '끝남', human_closed: '사람이 끝냄', queued: '대기' })[t.status] || taskStatusKo(t.status))}</text>
          <circle cx="${commitX}" cy="${r.y}" r="4.5" fill="var(--surface)" stroke="${r.color}" stroke-width="2"/>
          <rect x="${commitX + 6}" y="${r.y - 21}" width="${titleW}" height="15" rx="4" fill="var(--surface-2)" fill-opacity="0.95" stroke="var(--border)" stroke-width="0.8"/>
          <text x="${commitX + 12}" y="${r.y - 10}" font-size="9.5" font-weight="600" fill="var(--text)">${esc(titleTxt)}</text>
          ${t.pr_number ? `
            <rect x="${mergeX + 6}" y="${r.y - 9}" width="54" height="18" rx="9" fill="var(--cyan-bg)" stroke="var(--cyan-bd)"/>
            <text x="${mergeX + 33}" y="${r.y + 3}" text-anchor="middle" font-size="9" font-weight="700" font-family="monospace" fill="var(--cyan)">PR #${t.pr_number}</text>
          ` : ''}
        </g>
      `;
    }).join('');

    el.innerHTML = `
      ${renderAllViewBackBarHtml('영역 모두 보기')}
      <div class="toolbar area-toolbar">
        <div class="toolbar-left">
          ${modeSwitchHtml}
          <h2 class="sec-title">영역 경계 · 머지 순서 &amp; Git 브랜치 그래프</h2>
        </div>
        <div class="toolbar-right">
          <button class="btn sm" id="btnSyncGh">↻ GitHub 동기화</button>
          <button class="btn sm primary" id="btnAddArea">+ 영역 제안</button>
        </div>
      </div>

      ${calloutsHtml}

      <div class="area-map-box" data-mob-hidden="${mobPane !== 'git' ? '1' : '0'}">
        <div class="box-head svg-pz-head">
          <div class="svg-pz-head-left">
            <span>상단 맵 · 영역 경계 및 머지 순서</span>
            <span class="badge">${areas.length}개 영역</span>
          </div>
          <div class="svg-pz-controls" role="toolbar" aria-label="영역 경계 맵 확대 및 맞춤 도구">
            <span class="svg-pz-legend">클릭: 인스펙터 · 빨간 점선: 경계 침범</span>
            <div class="svg-pz-zoom-group">
              <button type="button" class="btn xs" id="btnAreaMapZoomOut" aria-label="영역 맵 축소" title="축소 (-)">−</button>
              <button type="button" class="btn xs svg-pz-pct" id="btnAreaMapActual" aria-label="영역 맵 100% 원본 크기" title="100% 실제 크기">100%</button>
              <button type="button" class="btn xs" id="btnAreaMapZoomIn" aria-label="영역 맵 확대" title="확대 (+)">+</button>
              <button type="button" class="btn xs active" id="btnAreaMapFit" aria-label="영역 맵 화면 맞춤 (Fit)" aria-pressed="true" title="전체 영역 맵 화면 맞춤 (Fit / 0)">맞춤</button>
            </div>
          </div>
        </div>
        <div class="area-map-scroll svg-pz-viewport area-map-viewport" id="areaMapViewport" tabindex="0" role="region" aria-label="영역 경계 맵 캔버스" data-graph-w="${mapW}" data-graph-h="${mapH}" data-graph-key="${esc(areaMapKey)}">
          <div class="svg-pz-stage" id="areaMapStage" style="width:${mapW}px;height:${mapH}px">
            <svg width="${mapW}" height="${mapH}" viewBox="0 0 ${mapW} ${mapH}" preserveAspectRatio="xMidYMid meet">
              <defs>
                <marker id="areaMergeArr" viewBox="0 0 10 10" refX="8" refY="5" markerWidth="6" markerHeight="6" orient="auto"><path d="M 0 1 L 10 5 L 0 9 z" fill="var(--cyan)"/></marker>
                <marker id="areaWarnArr" viewBox="0 0 10 10" refX="8" refY="5" markerWidth="6" markerHeight="6" orient="auto"><path d="M 0 1 L 10 5 L 0 9 z" fill="var(--red)"/></marker>
              </defs>
              ${mergeArrowsSvg}
              ${violationArcs.join('')}
              ${areaNodesSvg}
            </svg>
          </div>
          <div class="svg-pz-hint" aria-hidden="true">휠·두 손가락 줌 · 드래그 이동 · 더블클릭 100%/맞춤</div>
        </div>
      </div>

      ${renderBaaldaSummaryBarHtml(areas, mobPane)}

      <div class="area-cards-grid" data-mob-hidden="${mobPane !== 'cards' ? '1' : '0'}">
        ${areas.length ? areas.map((a, idx) => {
          const globs = parseList(a.scope_globs);
          const approved = Boolean(a.approved_by);
          const aTasks = state.tasks.filter(t => t.area_id === a.area_id);
          const actCnt = aTasks.filter(t => t.status !== 'done' && t.status !== 'human_closed' && t.status !== 'cancelled').length;
          const prCnt = aTasks.filter(t => t.pr_number).length;
          const isSel = state.selected?.type === 'area' && state.selected?.id === a.area_id;
          const curOrder = Number(a.merge_order || idx + 1);
          const editCnt = Math.max(1, globs.length);
          const viewCnt = allAreas.filter(o => o.area_id !== a.area_id && (Number(o.merge_order || 99) < curOrder || String(o.name).toLowerCase().includes('shared'))).length;
          const denyCnt = Math.max(0, allAreas.length - 1 - viewCnt);
          const branchTxt = a.branch || `area/${a.name}`;
          // ---- UXI-R05 (#57): 한글 상태 요약 · 담장 배지 · 최근 커밋 2건 미리보기 ----
          const stInfo = uxiAreaStatusText(a);
          const ownerLabel = uxiAreaOwnerLabel(a);
          const cardCommits = uxiAreaCommits(a).slice(0, 2);
          const areaDesc = String(a.description || '').trim();
          const branchUnsynced = isAreaBranchUnsynced(a);
          return `
            <article class="area-card ${isSel ? 'selected' : ''}" data-area-card="${esc(a.area_id)}" data-chain-idx="${idx}" tabindex="0">
              <div class="area-card-head">
                <div style="display:flex;align-items:center;gap:6px;min-width:0">
                  <span class="badge dark">#${a.merge_order || idx + 1}</span>
                  <b class="area-card-name">${esc(a.name)}</b>
                </div>
                <div style="display:flex;align-items:center;gap:6px;flex-shrink:0">
                  <span class="badge ${approved ? 'ok' : 'warn'}">${approved ? '✓ 승인' : '확인 대기'}</span>
                  <span class="area-card-chev mob-only" aria-hidden="true">›</span>
                </div>
              </div>
              <div class="area-branch-row">
                <button type="button" class="area-branch-chip" data-copy-text="${esc(branchTxt)}" title="브랜치명 복사" aria-label="브랜치명 복사">
                  <span class="mono">${esc(branchTxt)}</span>
                  <span aria-hidden="true">⧉</span>
                </button>
              </div>
              ${areaDesc ? `<div class="uxi-area-desc" title="${esc(areaDesc)}">${esc(areaDesc)}</div>` : ''}
              ${divergeBarHtml(a, { markEmpty: true })}
              <div class="uxi-diverge-txt">${esc(uxiDivergeText(a, defBranch))}</div>
              <div class="mob-area-globs mob-scroll-strip">${(globs.length ? globs : ['*']).slice(0, 6).map(globChipHtml).join('')}</div>
              <div class="uxi-area-status">
                <span class="uxi-st ${stInfo.problem ? 'is-problem' : (stInfo.unsynced ? 'muted' : '')}" title="${esc(stInfo.txt)}">${esc(stInfo.txt)}</span>
                <span class="badge uxi-owner-badge" title="영역 담당자">${icoSvg('user', 11)} 담당: ${esc(ownerLabel)}</span>
              </div>
              ${cardCommits.length ? `<div class="uxi-commits">${cardCommits.map(uxiCommitRowHtml).join('')}</div>` : ''}
              ${branchUnsynced ? `<div class="uxi-no-sync-note">실제 브랜치 커밋 미동기화 (main 직행 운영)</div>` : ''}
              <div class="area-card-foot">
                <details class="uxi-area-rules">
                  <summary>접근 규칙 보기 (쓰기/참조/금지)<span class="area-stat-sep mob-only" aria-hidden="true"></span></summary>
                  <div class="uxi-area-rules-body">쓰기 ${editCnt} · 참조 ${viewCnt} · 금지 ${denyCnt} · 활성 ${actCnt} · PR ${prCnt}</div>
                </details>
                <span>${a.updated_at ? fmtTimeAgo(a.updated_at) : '-'}</span>
              </div>
              ${!approved
                ? `<button type="button" class="btn sm emerald mob-area-approve-btn" data-approve-area="${esc(a.area_id)}">✓ 영역 경계 승인</button>
                   <button type="button" class="btn sm emerald mob-area-approve-compact mob-only" data-approve-area="${esc(a.area_id)}">✓ 승인</button>`
                : ''}
            </article>`;
        }).join('') : (hasAreaFilter ? renderAreaFilteredEmptyBox() : renderEmptyCoachingBox({
          title: '등록된 작업 영역(Area)이 없습니다',
          hint: '에이전트가 동시에 작업할 파일 경로 경계를 제안하고 승인하면 병렬 개발이 안전해집니다.',
          ctaAttr: 'data-empty-act="new-area"',
          ctaLabel: '+ 새 영역 제안',
          guideTab: 'glossary'
        }))}
      </div>

      <div class="git-graph-box ${state.mobGitFullscreen ? 'mob-fullscreen' : ''}" id="gitGraphBox" data-mob-hidden="${mobPane !== 'git' && !state.mobGitFullscreen ? '1' : '0'}">
        <div class="mob-fs-topbar">
          <b>Git 브랜치 그래프 (${esc(defBranch)})</b>
          <button type="button" class="mob-ico-btn" id="btnMobGitFsClose" aria-label="Git 그래프 전체화면 닫기">×</button>
        </div>
        <div class="box-head svg-pz-head">
          <div class="svg-pz-head-left">
            <span>하단 레일 · Git 브랜치 그래프 (${esc(defBranch)} 기준)</span>
            <span class="badge">${rails.length} 레일</span>
          </div>
          <div class="svg-pz-controls" role="toolbar" aria-label="Git 브랜치 그래프 확대 및 맞춤 도구">
            <span class="svg-pz-legend">실선: 하는 중/머지 · 점선: 대기 중</span>
            <div class="svg-pz-zoom-group">
              <button type="button" class="btn xs" id="btnGitGraphZoomOut" aria-label="브랜치 그래프 축소" title="축소 (-)">−</button>
              <button type="button" class="btn xs svg-pz-pct" id="btnGitGraphActual" aria-label="100% 원본 크기로 보기" title="100% 실제 크기">100%</button>
              <button type="button" class="btn xs" id="btnGitGraphZoomIn" aria-label="브랜치 그래프 확대" title="확대 (+)">+</button>
              <button type="button" class="btn xs active" id="btnGitGraphFit" aria-label="화면 맞춤 (Fit)" aria-pressed="true" title="전체 그래프 화면 맞춤 (Fit / 0)">맞춤</button>
            </div>
          </div>
        </div>
        <div class="git-graph-scroll svg-pz-viewport git-graph-viewport" id="gitGraphViewport" tabindex="0" role="region" aria-label="Git 브랜치 그래프 캔버스" data-graph-w="${graphW}" data-graph-h="${graphH}" data-graph-key="${esc(gitGraphKey)}">
          <div class="svg-pz-stage" id="gitGraphStage" style="width:${graphW}px;height:${graphH}px">
            <svg width="${graphW}" height="${graphH}" viewBox="0 0 ${graphW} ${graphH}" preserveAspectRatio="xMidYMid meet">
              <defs>
                <marker id="gitMergeArr" viewBox="0 0 10 10" refX="8" refY="5" markerWidth="6" markerHeight="6" orient="auto"><path d="M 0 1 L 10 5 L 0 9 z" fill="#10b981"/></marker>
              </defs>
              ${gitSvgContent}
            </svg>
          </div>
          <div class="svg-pz-hint" aria-hidden="true">휠·두 손가락 줌 · 드래그 이동 · 더블클릭 100%/맞춤</div>
        </div>
        <div class="mob-svg-fab-bar" role="toolbar" aria-label="모바일 Git 그래프 제어">
          <button type="button" class="btn sm" id="btnMobGitOut" aria-label="Git 그래프 축소">−</button>
          <button type="button" class="btn sm" id="btnMobGitActual" aria-label="Git 그래프 100% 실제 크기">100%</button>
          <button type="button" class="btn sm" id="btnMobGitFit" aria-label="Git 그래프 화면 맞춤">Fit</button>
          <button type="button" class="btn sm" id="btnMobGitIn" aria-label="Git 그래프 확대">+</button>
          <button type="button" class="btn sm primary" id="btnMobGitFull" aria-label="Git 그래프 전체화면 전환" aria-pressed="${state.mobGitFullscreen ? 'true' : 'false'}">${state.mobGitFullscreen ? '축소' : '전체화면'}</button>
        </div>
      </div>
    `;

    bindAreasEvents(el);
  }

  function initAreasPanZoomViewports(el) {
    flushPanZoomCleanups();
    const areaVp = el.querySelector('#areaMapViewport');
    const areaStage = el.querySelector('#areaMapStage');
    if (areaVp && areaStage) {
      mountSvgPanZoom({
        viewport: areaVp,
        stage: areaStage,
        graphW: Number(areaVp.dataset.graphW) || 820,
        graphH: Number(areaVp.dataset.graphH) || 190,
        graphKey: areaVp.dataset.graphKey,
        viewState: state.areaMapView || (state.areaMapView = { mode: 'fit', scale: 1, tx: 0, ty: 0, graphKey: '' }),
        btnOut: el.querySelector('#btnAreaMapZoomOut'),
        btnIn: el.querySelector('#btnAreaMapZoomIn'),
        btnActual: el.querySelector('#btnAreaMapActual'),
        btnFit: el.querySelector('#btnAreaMapFit'),
        interactiveSelector: '.svg-node-card, [data-approve-area]'
      });
    }
    const gitVp = el.querySelector('#gitGraphViewport');
    const gitStage = el.querySelector('#gitGraphStage');
    if (gitVp && gitStage) {
      mountSvgPanZoom({
        viewport: gitVp,
        stage: gitStage,
        graphW: Number(gitVp.dataset.graphW) || 820,
        graphH: Number(gitVp.dataset.graphH) || 220,
        graphKey: gitVp.dataset.graphKey,
        viewState: state.gitGraphView || (state.gitGraphView = { mode: 'fit', scale: 1, tx: 0, ty: 0, graphKey: '' }),
        btnOut: el.querySelector('#btnGitGraphZoomOut'),
        btnIn: el.querySelector('#btnGitGraphZoomIn'),
        btnActual: el.querySelector('#btnGitGraphActual'),
        btnFit: el.querySelector('#btnGitGraphFit'),
        interactiveSelector: '.svg-node-card'
      });
    }
  }

  function bindAreasEvents(el) {
    el.querySelectorAll('#areaModeSwitch button').forEach(b => b.addEventListener('click', () => {
      state.areaViewMode = b.dataset.amode;
      if (state.areaViewMode === 'baalda') state.mobAreaPane = 'baalda';
      else if (state.mobAreaPane === 'baalda') state.mobAreaPane = 'cards';
      renderAreasView(el);
    }));
    el.querySelectorAll('[data-mob-area-pane]').forEach(b => b.addEventListener('click', () => {
      const p = b.dataset.mobAreaPane;
      const changed = state.mobAreaPane !== p;
      state.mobAreaPane = p;
      state.areaViewMode = p === 'baalda' ? 'baalda' : 'map';
      triggerMobHaptic();
      renderAreasView(el);
      if (changed) el.scrollTop = 0;
      if (p === 'git') requestAnimationFrame(() => el.querySelector('#btnGitGraphFit')?.click());
    }));
    el.querySelectorAll('[data-mob-baalda-tab]').forEach(b => b.addEventListener('click', () => {
      state.mobBaaldaTab = b.dataset.mobBaaldaTab;
      triggerMobHaptic();
      renderAreasView(el);
    }));
    const setGitFullscreen = (open) => {
      state.mobGitFullscreen = Boolean(open);
      const box = el.querySelector('#gitGraphBox');
      if (box) box.classList.toggle('mob-fullscreen', state.mobGitFullscreen);
      const fullBtn = el.querySelector('#btnMobGitFull');
      if (fullBtn) {
        fullBtn.setAttribute('aria-pressed', state.mobGitFullscreen ? 'true' : 'false');
        fullBtn.textContent = state.mobGitFullscreen ? '축소' : '전체화면';
      }
      if (state.mobGitFullscreen) {
        MobLayerStack.pushLayer('gitfs', () => setGitFullscreen(false));
      } else {
        MobLayerStack.popLayer('gitfs');
      }
      requestAnimationFrame(() => {
        el.querySelector('#btnGitGraphFit')?.click();
      });
    };
    el.querySelector('#btnMobGitOut')?.addEventListener('click', () => el.querySelector('#btnGitGraphZoomOut')?.click());
    el.querySelector('#btnMobGitActual')?.addEventListener('click', () => el.querySelector('#btnGitGraphActual')?.click());
    el.querySelector('#btnMobGitIn')?.addEventListener('click', () => el.querySelector('#btnGitGraphZoomIn')?.click());
    el.querySelector('#btnMobGitFit')?.addEventListener('click', () => el.querySelector('#btnGitGraphFit')?.click());
    el.querySelector('#btnMobGitFull')?.addEventListener('click', () => setGitFullscreen(!state.mobGitFullscreen));
    el.querySelector('#btnMobGitFsClose')?.addEventListener('click', () => setGitFullscreen(false));
    el.querySelectorAll('[data-area-filter]').forEach(b => b.addEventListener('click', () => {
      state.areaFilter = b.dataset.areaFilter;
      renderAreasView(el);
    }));
    el.querySelectorAll('[data-area-clear-filters]').forEach(b => b.addEventListener('click', () => {
      state.areaFilter = 'all';
      state.search = '';
      syncSearchInputUi();
      syncUrlHashState();
      renderAreasView(el);
    }));
    el.querySelectorAll('[data-area-sort]').forEach(b => b.addEventListener('click', () => {
      const k = b.dataset.areaSort;
      if (state.areaSortKey === k) state.areaSortDir *= -1;
      else { state.areaSortKey = k; state.areaSortDir = 1; }
      renderAreasView(el);
    }));
    el.querySelectorAll('[data-copy-text]').forEach(b => b.addEventListener('click', async e => {
      e.stopPropagation();
      const txt = b.dataset.copyText || '';
      try { await navigator.clipboard.writeText(txt); toast(`복사됨: ${txt}`, 'ok'); }
      catch { toast(txt, 'info'); }
    }));
    el.querySelectorAll('[data-jump-thread]').forEach(b => b.addEventListener('click', async e => {
      e.stopPropagation();
      await openRef({ kind: 'decision', id: b.dataset.jumpThread });
    }));
    el.querySelectorAll('[data-rebase-area]').forEach(b => b.addEventListener('click', async e => {
      e.stopPropagation();
      await createRebaseTask(b.dataset.rebaseArea, b.dataset.rebaseName);
    }));
    // R06-03: 머지 순서 체인 호버 하이라이트
    const areaCards = Array.from(el.querySelectorAll('.area-card[data-chain-idx]'));
    areaCards.forEach(card => {
      card.addEventListener('mouseenter', () => {
        const idx = Number(card.dataset.chainIdx);
        areaCards.forEach(c => {
          const ci = Number(c.dataset.chainIdx);
          const near = Math.abs(ci - idx) <= 1;
          c.classList.toggle('chain-dim', !near);
          c.classList.toggle('chain-lit', near && ci !== idx);
        });
      });
      card.addEventListener('mouseleave', () => {
        areaCards.forEach(c => c.classList.remove('chain-dim', 'chain-lit'));
      });
      card.addEventListener('keydown', ev => {
        const idx = areaCards.indexOf(card);
        if (ev.key === 'ArrowDown' || ev.key === 'ArrowRight') {
          ev.preventDefault();
          const nxt = areaCards[(idx + 1) % areaCards.length];
          if (nxt) { state._refocusAreaId = nxt.dataset.areaCard; nxt.click(); }
        } else if (ev.key === 'ArrowUp' || ev.key === 'ArrowLeft') {
          ev.preventDefault();
          const prv = areaCards[(idx - 1 + areaCards.length) % areaCards.length];
          if (prv) { state._refocusAreaId = prv.dataset.areaCard; prv.click(); }
        }
      });
    });
    if (state._refocusAreaId) {
      const targetId = state._refocusAreaId;
      state._refocusAreaId = null;
      const targetCard = areaCards.find(c => c.dataset.areaCard === targetId);
      if (targetCard) requestAnimationFrame(() => targetCard.focus());
    }
    el.querySelector('#btnOpenBaaldaTab')?.addEventListener('click', () => {
      state.areaViewMode = 'baalda';
      renderAreasView(el);
    });
    el.querySelectorAll('[data-baalda-area]').forEach(b => b.addEventListener('click', e => {
      state.baaldaAreaId = b.dataset.baaldaArea;
      if (state.baaldaAreaId) { e.preventDefault(); openRef({ kind: 'area', id: state.baaldaAreaId }); }
    }));
    el.querySelector('#mobBaaldaAreaSel')?.addEventListener('change', e => {
      state.baaldaAreaId = e.target.value;
      triggerMobHaptic();
      renderAreasView(el);
    });
    el.querySelectorAll('[data-inspect-area]').forEach(b => b.addEventListener('click', e => {
      e.preventDefault();
      e.stopPropagation();
      const aid = b.dataset.inspectArea;
      if (aid) { state.baaldaAreaId = aid; openRef({ kind: 'area', id: aid }); }
    }));
    el.querySelector('#btnSyncGh')?.addEventListener('click', () => syncGithub());
    el.querySelector('#btnAddArea')?.addEventListener('click', openAddAreaModal);
    el.querySelectorAll('[data-approve-area]').forEach(b => b.addEventListener('click', async e => {
      e.stopPropagation();
      try {
        await api(`/api/areas/${encodeURIComponent(b.dataset.approveArea)}/approve`, { method: 'POST', body: JSON.stringify({ approved_by: 'human' }) });
        toast('영역이 승인되었습니다.', 'ok');
        await refreshAll();
      } catch (err) { toast(err.message, 'err'); }
    }));
    el.querySelectorAll('[data-area-card]').forEach(c => c.addEventListener('click', e => {
      // UXI-R05: 규칙 details 토글·SHA 복사 시에는 인스펙터를 열지 않는다
      if (e.target.closest('[data-approve-area], button, details.uxi-area-rules, .uxi-sha')) return;
      const aid = c.dataset.areaCard;
      if (aid) { e.preventDefault(); state.baaldaAreaId = aid; openRef({ kind: 'area', id: aid }); }
    }));
    el.querySelectorAll('[data-task-jump]').forEach(n => n.addEventListener('click', e => {
      const tid = n.dataset.taskJump;
      if (tid) { e.preventDefault(); openRef({ kind: 'task', id: tid }); }
    }));
    initAreasPanZoomViewports(el);
    bindAllViewBackBar(el);
  }
