
  // =========================================================
  // 뷰 ④ PR·배포 (inflight 라이트 톤)
  // =========================================================
  function renderInflightView(el) {
    const inf = state.inflight || { summary: {}, sections: [] };
    const sum = inf.summary || {};
    const bd = sum.need_you_breakdown || {};
    const tb = sum.time_breakdown_pct || {};
    const nowMs = sum.now_ms || Date.now();
    const range = sum.range || { min_ms: nowMs - 3600000, max_ms: nowMs + 2700000 };
    const hasPrNumber = it => {
      if (!it || it.pr_number === null || it.pr_number === undefined || it.pr_number === '') return false;
      const n = Number(it.pr_number);
      return Number.isFinite(n) && n > 0;
    };
    const openRefFn = (typeof window !== 'undefined' && typeof window.openRef === 'function')
      ? window.openRef
      : ((typeof globalThis !== 'undefined' && typeof globalThis.openRef === 'function')
        ? globalThis.openRef
        : (typeof openRef === 'function' ? openRef : null));
    const infSecOrder = { failing: 0, merge_queue: 1, ready_review: 2, verifying: 3, coding: 4, shipping: 5, landed: 6 };
    const rawSectionsAll = [...(inf.sections || [])]
      .sort((a, b) => (infSecOrder[a.key] ?? 99) - (infSecOrder[b.key] ?? 99))
      .map(sec => ({
        ...sec,
        items: (sec.items || []).filter(hasPrNumber),
      }));
    state.infStageFilter = state.infStageFilter || 'all';
    state.infOneWayOnly = Boolean(state.infOneWayOnly);
    const rawSections = rawSectionsAll.map(sec => ({
      ...sec,
      items: (sec.items || []).filter(it => state.infStageFilter === 'landed' || !isMergedPrItem(it, sec.key)),
    }));
    const infSecLabel = sec => ({
      failing: '확인할 일 · 실패',
      ready_review: '확인 대기',
      verifying: '검증 기다림',
      merge_queue: '병합 대기',
      coding: '하는 중',
      shipping: '배포 중',
      landed: '완료'
    }[sec.key] || sec.label || sec.key);
    const infSecIconMap = { failing: 'alert', ready_review: 'eye', verifying: 'gear', merge_queue: 'rocket', coding: 'edit', shipping: 'box', landed: 'check' };
    const infSecIcon = key => (infSecIconMap[key] ? icoSvg(infSecIconMap[key], 12) : '');
    const pid = activeProjectIdFallback();
    const proj = state.projects.find(p => p.project_id === pid);
    const ghSlug = proj && isSafeGithubSlug(proj.repo) ? proj.repo.trim() : '';

    const allItems = rawSectionsAll.flatMap(sec => (sec.items || []).map(it => ({ ...it, _secKey: sec.key })));
    const openItems = allItems.filter(it => !isMergedPrItem(it, it._secKey));
    const isOneWayItem = it => it.merge_danger_door === 'one-way' || String(it.need_you_reason || '').toLowerCase().includes('one-way');
    const isCiFailing = it => {
      const raw = String(it && it.ci_status != null ? it.ci_status : '').trim().toLowerCase();
      return raw === 'failing';
    };
    const isBlockedItem = it => String(it && it.status || '').trim().toLowerCase() === 'blocked';
    const hasValidForecastMin = val => val !== null && val !== undefined && val !== '' && Number.isFinite(Number(val));
    const isFailingItem = it => it._secKey === 'failing' || it.section === 'failing' || isCiFailing(it) || isBlockedItem(it);
    const isReviewItem = it => it._secKey === 'ready_review' || it._secKey === 'to_approve' || it.section === 'ready_review';
    const isShippingItem = it => it._secKey === 'shipping' || it.section === 'shipping';
    const isLandedItem = it => it._secKey === 'shipped' || it._secKey === 'landed' || it.section === 'shipped' || isMergedPrItem(it, it._secKey);

    const matchStageFilter = it => {
      if (state.infOneWayOnly && !isOneWayItem(it)) return false;
      if (state.infStageFilter === 'need_you') return Boolean(it.need_you || isPrMergeReady(it, it._secKey)) && !isMergedPrItem(it, it._secKey);
      if (state.infStageFilter === 'failing') return isFailingItem(it) && !isMergedPrItem(it, it._secKey);
      if (state.infStageFilter === 'review') return (isReviewItem(it) || isPrMergeReady(it, it._secKey)) && !isMergedPrItem(it, it._secKey);
      if (state.infStageFilter === 'shipping') return isShippingItem(it) && !isMergedPrItem(it, it._secKey);
      if (state.infStageFilter === 'landed') return isLandedItem(it);
      if (state.infStageFilter === 'coding') return !isFailingItem(it) && !isReviewItem(it) && !isShippingItem(it) && !isLandedItem(it);
      return !isMergedPrItem(it, it._secKey);
    };

    const sections = rawSections
      .filter(sec => state.infStageFilter === 'landed' || (sec.key !== 'landed' && sec.key !== 'shipped'))
      .map(sec => ({
        ...sec,
        items: (sec.items || []).filter(it => matchSearch(it.id, it.title, it.area_name, it.pr_number, it.assignee?.display_name) && matchStageFilter({ ...it, _secKey: sec.key })),
      }));

    const cntAll = openItems.length;
    const cntNeed = openItems.filter(it => it.need_you || isPrMergeReady(it, it._secKey)).length;
    const cntFail = openItems.filter(isFailingItem).length;
    const cntReview = openItems.filter(it => isReviewItem(it) || isPrMergeReady(it, it._secKey)).length;
    const cntShip = openItems.filter(isShippingItem).length;
    const cntLanded = allItems.filter(isLandedItem).length;
    const cntCoding = Math.max(0, cntAll - cntFail - openItems.filter(isReviewItem).length - cntShip);
    const urgentPr = openItems.find(it => isPrMergeReady(it, it._secKey) || it.need_you || isOneWayItem(it) || isFailingItem(it));
    const projDeployUrl = safeHttpUrl(proj && proj.deploy_url);
    const inflightMs = ((state.overview && state.overview.milestones) || (state.wbs && state.wbs.milestones) || [])
      .filter(m => !pid || !m.project_id || m.project_id === pid);
    const msDoneCnt = inflightMs.filter(m => Number(m.pct || 0) >= 100 || String(m.status || '') === 'done').length;
    const msPctAvg = inflightMs.length ? Math.round(inflightMs.reduce((acc, m) => acc + Number(m.pct || 0), 0) / inflightMs.length) : 0;
    const visibleInflightPrCount = sections.reduce((acc, sec) => acc + (sec.items || []).length, 0);
    const deployStripHtml = proj ? `
      <div class="uxi-deploy-strip${visibleInflightPrCount ? ' uxi-deploy-strip-has-prs' : ''}" role="region" aria-label="배포 대상 요약">
        ${projDeployUrl ? `<a class="deploy-chip" href="${esc(projDeployUrl)}" target="_blank" rel="noopener noreferrer" title="실제 배포 URL 열기">${icoSvg('globe', 12)} 배포 URL</a>` : '<span class="deploy-chip" data-noref="no-url">' + icoSvg('globe', 12) + ' 배포 URL 미등록</span>'}
        <span class="deploy-chip" data-noref="meta">환경 ${esc(proj.deploy_env || '미지정')}</span>
        <span class="deploy-chip" data-noref="meta">브랜치 ${esc(proj.default_branch || 'main')}</span>
        <span class="deploy-ms" data-noref="summary">목표 ${msDoneCnt}/${inflightMs.length} 완료 · 평균 ${msPctAvg}%</span>
      </div>` : '';

    const p2pStages = [
      { key: 'coding', num: '1', label: '하는 중', cnt: cntCoding, tip: '에이전트 구현·커밋 진행' },
      { key: 'failing', num: '2', label: '막힘 · 실패', cnt: cntFail, tip: 'CI 검사 실패·막힘 항목' },
      { key: 'review', num: '3', label: '확인 대기', cnt: cntReview, tip: '검토·병합 대기 항목' },
      { key: 'need_you', num: '4', label: '확인할 일', cnt: cntNeed, tip: '승인 필수·병합 대기' },
      { key: 'shipping', num: '5', label: '배포 중', cnt: cntShip, tip: '머지 큐·배포 진행' },
      { key: 'landed', num: '6', label: '완료', cnt: cntLanded, tip: 'main 병합·배포 완료' },
    ];

    // NOW 기준선을 ~72% 지점에 배치하고, 우측 28% 예측 영역(최소 now + 45분) 확보
    let maxForecastMs = Math.max(Number(range.max_ms || nowMs), nowMs + 45 * 60000);
    sections.forEach(sec => {
      (sec.items || []).forEach(it => {
        (it.rail || []).forEach(seg => {
          if (seg.end_ms && Number(seg.end_ms) > maxForecastMs) maxForecastMs = Number(seg.end_ms);
        });
      });
    });
    const NOW_PCT = 72;
    const pastSpan = Math.max(1, nowMs - Number(range.min_ms));
    const futureSpan = Math.max(45 * 60000, maxForecastMs - nowMs);
    const pctPos = ms => {
      const t = Number(ms);
      if (t <= nowMs) {
        return Math.max(0, Math.min(NOW_PCT, ((t - Number(range.min_ms)) / pastSpan) * NOW_PCT));
      }
      return Math.max(NOW_PCT, Math.min(98, NOW_PCT + ((t - nowMs) / futureSpan) * (98 - NOW_PCT)));
    };
    const nowPct = NOW_PCT;
    const lastSyncTxt = state._lastGhSyncAt ? `동기화: ${fmtTimeAgo(state._lastGhSyncAt)}` : '동기화 기록 없음';
    const nextLiveMin = (sum.next_live && hasValidForecastMin(sum.next_live.live_in_min))
      ? Number(sum.next_live.live_in_min)
      : null;

    const stageIndexOf = (it, secKey) => {
      const obj = { ...it, _secKey: secKey };
      if (isLandedItem(obj)) return { idx: 6, label: '완료', tone: 'ok' };
      if (isShippingItem(obj)) return { idx: 5, label: '배포 중', tone: 'cyan' };
      if (isPrMergeReady(it, secKey)) return { idx: 4, label: '병합만 하면 끝나요', tone: 'ok' };
      if (it.need_you) return { idx: 4, label: '확인할 일', tone: 'warn' };
      if (isReviewItem(obj)) return { idx: 3, label: '확인 대기', tone: 'indigo' };
      if (isCiFailing(obj)) return { idx: 2, label: 'CI 실패', tone: 'danger' };
      if (isBlockedItem(obj)) return { idx: 2, label: '막힘', tone: 'warn' };
      if (isFailingItem(obj)) return { idx: 2, label: '확인할 일', tone: 'danger' };
      return { idx: 1, label: '하는 중', tone: 'soft' };
    };
    const urgentReasonTxt = urgentPr
      ? (isPrMergeReady(urgentPr, urgentPr._secKey)
        ? '병합만 하면 끝나요'
        : ((isBlockedItem(urgentPr) && !isCiFailing(urgentPr))
          ? (urgentPr.need_you_reason && !/CI\s*실패/i.test(String(urgentPr.need_you_reason)) ? urgentPr.need_you_reason : '막힘')
          : (urgentPr.need_you_reason || (isCiFailing(urgentPr) ? 'CI 실패' : '확인할 일'))))
      : '';

    el.innerHTML = `
      ${renderAllViewBackBarHtml('PR 모두 보기')}
      <div class="toolbar inf-toolbar-desktop">
        <div class="toolbar-left">
          <h2 class="sec-title">PR · 배포 파이프라인</h2>
          <button type="button" class="btn xs ghost" id="btnInfExpandAll">모두 펼침</button>
          <button type="button" class="btn xs ghost" id="btnInfCollapseAll">모두 접기</button>
          <button type="button" class="btn xs ${state.infOneWayOnly ? 'danger' : ''}" id="btnInfOneWay" aria-pressed="${state.infOneWayOnly ? 'true' : 'false'}">승인 필수만</button>
          <div class="seg-pill" id="infDensitySwitch" role="group" aria-label="PR 목록 행 간격 조절" title="목록 행 높이·간격 조절">
            ${(() => {
              let d = 'normal';
              try { const v = localStorage.getItem('pt.inf.density'); if (v === 'compact' || v === 'relaxed') d = v; } catch {}
              return `<button type="button" data-inf-density="compact" class="${d === 'compact' ? 'active' : ''}">조밀</button><button type="button" data-inf-density="normal" class="${d === 'normal' ? 'active' : ''}">보통</button><button type="button" data-inf-density="relaxed" class="${d === 'relaxed' ? 'active' : ''}">여유</button>`;
            })()}
          </div>
        </div>
        <div class="toolbar-right">
          <span class="mono muted" style="font-size:11.5px">${esc(lastSyncTxt)}</span>
          <button class="btn sm" id="btnInfSyncGh">↻ GitHub 동기화</button>
          <button class="btn sm" id="btnRefreshInflight">↻ 새로고침</button>
        </div>
      </div>

      ${urgentPr ? `
        <div class="inf-need-banner" role="alert">
          <div class="inf-need-main">
            <span class="inf-need-headline"><span class="dot danger pulse" aria-hidden="true"></span> <b class="tabular-nums">확인할 일 ${cntNeed}건</b><span class="inf-need-pr-inline"> · ${hasPrNumber(urgentPr) ? `PR #${urgentPr.pr_number}` : 'PR 없음'}</span></span>
            <span class="inf-need-desc-desktop">${hasPrNumber(urgentPr) ? `PR #${urgentPr.pr_number} ` : ''}${esc(truncText(urgentPr.title, 48))} (${esc(urgentReasonTxt)})</span>
          </div>
          <button type="button" class="btn xs danger inf-need-cta" data-inf-jump="${esc(urgentPr.id)}">확인</button>
        </div>
      ` : ''}

      <div class="inf-p2p-stepper kdx-promo-pipe" role="group" aria-label="6단계 Path to Production 스테퍼">
        ${p2pStages.map(st => `
          <button type="button" class="inf-p2p-step kdx-promo-step ${state.infStageFilter === st.key ? 'active' : ''}" data-inf-stage="${st.key}" aria-pressed="${state.infStageFilter === st.key ? 'true' : 'false'}" title="${esc(st.tip)}">
            <span><span class="st-num">${st.num}.</span> ${st.label}</span>
            <span class="st-cnt tabular-nums">${st.cnt}</span>
          </button>
        `).join('')}
      </div>

      <div class="pf-filter-bar inf-stage-bar ${state.infStageFilter !== 'all' ? 'inf-stage-filtered' : ''}">
        <div class="pf-pills mob-scroll-strip" role="group" aria-label="파이프라인 단계 필터">
          <button type="button" class="pf-pill ${state.infStageFilter === 'all' ? 'active' : ''}" data-inf-stage="all">전체 <span class="cnt tabular-nums">${cntAll}</span></button>
          <button type="button" class="pf-pill ${state.infStageFilter === 'need_you' ? 'active' : ''}" data-inf-stage="need_you">확인할 일 <span class="cnt tabular-nums">${cntNeed}</span></button>
          <button type="button" class="pf-pill ${state.infStageFilter === 'failing' ? 'active' : ''}" data-inf-stage="failing">막힘 · 실패 <span class="cnt tabular-nums">${cntFail}</span></button>
          <button type="button" class="pf-pill ${state.infStageFilter === 'review' ? 'active' : ''}" data-inf-stage="review">확인 대기 <span class="cnt tabular-nums">${cntReview}</span></button>
          <button type="button" class="pf-pill ${state.infStageFilter === 'coding' ? 'active' : ''}" data-inf-stage="coding">하는 중 <span class="cnt tabular-nums">${cntCoding}</span></button>
          <button type="button" class="pf-pill ${state.infStageFilter === 'landed' ? 'active' : ''}" data-inf-stage="landed">완료 <span class="cnt tabular-nums">${cntLanded}</span></button>
        </div>
        <span class="mono muted inf-stage-count-desktop tabular-nums" style="font-size:10.5px" data-noref="summary">표시 중: ${sections.reduce((a, s) => a + s.items.length, 0)}/${cntAll}건</span>
        <button type="button" class="btn xs inf-stage-clear" data-inf-stage="all" title="단계 필터 해제">필터 해제</button>
      </div>

      <div class="mob-inf-telemetry mob-scroll-strip" role="region" aria-label="파이프라인 요약 및 빠른 필터">
        <span class="mob-inf-stat">${nextLiveMin !== null ? `예상 <b class="tabular-nums">${esc(fmtMin(nextLiveMin))}</b> · ` : ''}완료 <b class="tabular-nums">${cntLanded}건</b> · ${esc(lastSyncTxt)}</span>
        <div class="mob-inf-chips">
          <button type="button" class="mob-inf-chip ${state.infOneWayOnly ? 'active-danger' : ''}" id="btnMobInfOneWay" aria-pressed="${state.infOneWayOnly ? 'true' : 'false'}">${icoSvg('shield', 12)} 승인 필수</button>
          <button type="button" class="mob-inf-chip" id="btnMobInfSync" aria-label="GitHub 동기화">↻ 동기화</button>
        </div>
      </div>

      <details class="kdx-inf-meta-fold">
        <summary><span>배포·요약 · 확인할 일 <b class="tabular-nums">${cntNeed}건</b>${nextLiveMin !== null ? ` · 예상 <b class="tabular-nums">${esc(fmtMin(nextLiveMin))}</b>` : ''} · 완료 <b class="tabular-nums">${cntLanded}건</b></span><span class="muted">상세 펼치기 ▾</span></summary>
        ${deployStripHtml}
        <div class="inflight-summary">
        <div>
          <div class="muted" style="font:700 11.5px var(--sans)">확인할 일</div>
          <div class="tabular-nums" style="font:800 18px var(--sans);color:${cntNeed > 0 ? 'var(--amber)' : 'var(--text)'}">${cntNeed}건</div>
          <div class="muted tabular-nums" style="font-size:11.5px">승인 ${bd.to_approve || 0} · 실패 ${bd.failing || 0} · 늦어질 수 있음 ${bd.review_risk || 0}</div>
        </div>
        <div>
          <div class="muted" style="font:700 11.5px var(--sans)">배포 일정</div>
          <div class="tabular-nums" style="font:800 18px var(--sans);color:${nextLiveMin !== null ? 'var(--cyan)' : 'var(--muted)'}">${nextLiveMin !== null ? `예상 ${fmtMin(nextLiveMin)}` : '-'}</div>
          <div class="muted" style="font-size:11.5px;overflow:hidden;text-overflow:ellipsis;white-space:nowrap">${nextLiveMin !== null ? esc(`#${sum.next_live.pr_number || ''} ${sum.next_live.title}`) : '예측 기록 없음'}</div>
        </div>
        <div>
          <div class="muted" style="font:700 11.5px var(--sans)">배포 완료</div>
          <div class="tabular-nums" style="font:800 18px var(--sans);color:var(--emerald-dark)">${cntLanded}건</div>
          <div class="muted" style="font-size:11.5px">최근 병합 완료</div>
        </div>
        <div>
          <div class="muted" style="font:600 10px var(--mono)">시간 분포</div>
          <div class="dist-bar" title="하는 중 ${tb.agent_work || 0}% / 검증 기다림 ${tb.verifying || 0}% / 확인 대기 ${tb.ready_wait || 0}% / 실패 ${tb.failing || 0}%">
            <div style="width:${tb.agent_work || 0}%;background:var(--muted)"></div>
            <div style="width:${tb.verifying || 0}%;background:var(--violet)"></div>
            <div style="width:${tb.ready_wait || 0}%;background:var(--emerald)"></div>
            <div style="width:${tb.failing || 0}%;background:var(--red)"></div>
            <div style="width:${tb.shipping || 0}%;background:var(--cyan)"></div>
          </div>
          <div class="muted tabular-nums" style="font:500 10px var(--mono);margin-top:4px">하는 중 ${tb.agent_work || 0}% · 대기 ${tb.ready_wait || 0}% · 실패 ${tb.failing || 0}%</div>
        </div>
      </div>
      </details>

      ${sections.reduce((a, s) => a + s.items.length, 0) === 0 ? renderEmptyCoachingBox({
        title: cntAll === 0 ? '열린 PR이 없습니다' : '선택한 단계에 해당하는 PR이 없습니다',
        hint: cntAll === 0
          ? '에이전트가 할일을 맡아 브랜치와 PR을 열면 CI·확인·병합 상태가 자동으로 표시됩니다.'
          : '단계 필터를 전체로 전환하면 모든 열린 PR을 볼 수 있습니다.',
        ctaAttr: cntAll === 0 ? 'data-empty-act="go-tasks"' : 'data-inf-stage="all"',
        ctaLabel: cntAll === 0 ? '할일 보드 열기' : '전체 단계 보기',
        guideTab: 'quickstart'
      }) : ''}

      <div class="inflight-board" id="infBoardWrap" data-inf-density="${(() => {
        try { const v = localStorage.getItem('pt.inf.density'); if (v === 'compact' || v === 'relaxed') return v; } catch {}
        return 'normal';
      })()}" style="${(() => {
        let sp = 48;
        try { const s = Number(localStorage.getItem('pt.inf.splitPct')); if (Number.isFinite(s) && s >= 26 && s <= 76) sp = s; } catch {}
        return `--inf-split:${sp}%`;
      })()}">
        <div class="inf-left" id="infLeftScroll">
          ${sections.map(sec => {
            const collapsed = state.inflightCollapsed.has(sec.key);
            const items = sec.items || [];
            return `
              <div class="inf-sec-head ${items.length === 0 ? 'inf-sec-empty' : ''}" data-inf-sec="${esc(sec.key)}">
                <span>${collapsed ? '▸' : '▾'} ${infSecIcon(sec.key)} ${esc(infSecLabel(sec))}</span>
                <span class="badge">${items.length}</span>
              </div>
              ${collapsed ? '' : items.map(it => {
                // OPS-02: 인스펙터가 열려 있을 때만 선택 카드 하이라이트 — 닫힌 잔여 cyan 표시 방지
                const inspOpen = isMobileViewport()
                  ? Boolean(document.getElementById('rightInspector')?.classList.contains('mob-open'))
                  : Boolean(state.desktopInspOpen);
                const isSel = inspOpen && state.selected && state.selected.id === `INF:${it.id}`;
                const hasOwnPr = hasPrNumber(it);
                const ciRaw = hasOwnPr ? String(it.ci_status != null ? it.ci_status : '').trim().toLowerCase() : '';
                const ciFail = ciRaw === 'failing';
                const ciPending = ciRaw === 'pending';
                const ciPass = ciRaw === 'passing' || ciRaw === 'passed' || ciRaw === 'success';
                const blockedOnly = isBlockedItem(it) && !ciFail;
                const ciPill = ciFail
                  ? '<span class="badge danger">✕ CI 실패</span>'
                  : ciPending
                    ? '<span class="badge warn">◌ CI 대기</span>'
                    : ciPass
                      ? '<span class="badge ok">✓ CI 통과</span>'
                      : '<span class="badge">CI 기록 없음</span>';
                const dangerPill = isOneWayItem(it)
                  ? '<span class="badge danger">' + icoSvg('shield', 11) + ' 승인 필수</span>'
                  : (it.merge_danger_door === 'two-way' ? '<span class="badge ok">자동 가능</span>' : '');
                const hasItemForecast = hasValidForecastMin(it.forecast_live_in_min);
                const itemForecastMin = hasItemForecast ? Number(it.forecast_live_in_min) : null;
                const deltaPill = hasItemForecast
                  ? `<span class="badge ${itemForecastMin > 60 ? 'warn' : 'indigo'}">예상 +${itemForecastMin}m</span>`
                  : '';
                const mergeReady = isPrMergeReady(it, sec.key);
                const rawReasonBase = String(it.need_you_reason || '').replace(/one-way/gi, '승인 필수').replace(/two-way/gi, '자동 가능').replace(/대표\s*확인\s*필요/g, '확인할 일').replace(/작업\s*차단됨/g, '막힘').trim();
                const rawReason = hasOwnPr ? rawReasonBase : rawReasonBase.replace(/영역\s*위반/g, '').trim();
                const needYouTxt = mergeReady
                  ? '병합만 하면 끝나요'
                  : (blockedOnly
                    ? (rawReason && !/CI\s*실패/i.test(rawReason) ? rawReason : '막힘')
                    : (rawReason || (ciFail ? 'CI 실패 — 확인할 일' : '확인할 일')));
                const blockedLabel = needYouTxt === '막힘' ? '막힘' : (needYouTxt.includes('막힘') ? needYouTxt : `막힘 · ${needYouTxt}`);
                const badgeHtml = mergeReady
                  ? `<span class="badge ok" title="GitHub에서 병합하면 완료됩니다">병합만 하면 끝나요</span>`
                  : (blockedOnly
                    ? `<span class="badge warn" title="${esc(needYouTxt)}">${esc(blockedLabel)}</span>`
                    : (it.need_you && (hasOwnPr || rawReason)
                      ? `<span class="badge ${(ciFail || it.section === 'failing') ? 'danger' : 'warn'}" title="${esc(needYouTxt)}">${esc(needYouTxt)}</span>`
                      : (ciPass ? '<span class="badge ok">정상</span>' : '<span class="badge" data-noref="no-status">상태 기록 없음</span>')));
                const verifierModel = typeof it.verifier_model === 'string' ? it.verifier_model.trim() : '';
                const verifierId = typeof it.verifier_id === 'string' ? it.verifier_id.trim() : '';
                const verifierLabel = verifierModel || (verifierId ? resolvePeerDisplayName(verifierId) : '아직 검증 없음');
                const verifierPill = `<span class="kdx-meta-chip">· ${esc(verifierLabel)}</span>`;
                const copyRef = hasOwnPr ? `#${it.pr_number}` : (it.branch || it.id);
                const shaShort = it.head_sha ? String(it.head_sha).slice(0, 7) : '';
                const stMeta = stageIndexOf(it, sec.key);
                const dotsHtml = [1, 2, 3, 4, 5, 6].map(n => `<span class="inf-dot ${n < stMeta.idx ? 'done' : n === stMeta.idx ? `cur tone-${stMeta.tone}` : ''}"></span>`).join('');
                const prFilesArr = hasOwnPr && Array.isArray(it.pr_files) ? it.pr_files : [];
                const ciChecksArr = hasOwnPr && Array.isArray(it.ci_checks) ? it.ci_checks : [];
                const changedFilesCnt = hasOwnPr ? Number(it.pr_changed_files || prFilesArr.length || 0) : 0;
                const diffPill = hasOwnPr && changedFilesCnt > 0
                  ? `<span class="badge indigo tabular-nums" title="변경 규모">+${Number(it.pr_additions || 0)} -${Number(it.pr_deletions || 0)} · ${changedFilesCnt}파일</span>`
                  : '';
                const firstFailedCheck = hasOwnPr
                  ? ciChecksArr.find(c => String(c.conclusion || c.status || '').toLowerCase() === 'failure' || String(c.conclusion || '').toLowerCase() === 'failed')
                  : null;
                const failCheckPill = firstFailedCheck
                  ? `<span class="badge danger inf-pr-fail" title="실패한 CI 체크">✕ ${esc(firstFailedCheck.name || 'CI')} 실패</span>`
                  : '';
                const issueUrl = safeHttpUrl(it.issue_url);
                const prRefAttr = (openRefFn && hasOwnPr) ? ` data-ref="pr:${esc(String(it.pr_number))}"` : '';
                const issuePill = it.issue_number
                  ? (it.issue_url && issueUrl ? `<a class="badge cyan" href="${esc(issueUrl)}" target="_blank" rel="noopener noreferrer" onclick="event.stopPropagation()" title="연결된 이슈 열기">#${esc(it.issue_number)} 이슈</a>` : `<span class="badge cyan" data-noref="no-url">#${esc(it.issue_number)} 이슈</span>`)
                  : '';
                const prSummaryLine = hasOwnPr ? String(it.pr_summary || it.task_description || '').replace(/\s+/g, ' ').trim() : String(it.task_description || '').replace(/\s+/g, ' ').trim();
                const ghPrUrl = safeGithubPrUrl(it.pr_url || it.pr_html_url || (ghSlug && hasOwnPr ? `https://github.com/${encodeURI(ghSlug)}/pull/${Number(it.pr_number)}` : ''));
                const showStackPill = it.stack && Number(it.stack.total || 0) > 1;
                const hasGlance = Boolean(prSummaryLine || diffPill || failCheckPill || issuePill);
                const areaRefAttr = (openRefFn && it.area_id) ? ` data-ref="area:${esc(String(it.area_id))}"` : '';
                const itIsHuman = isHumanAssignedTask(it) || String(it.assignee?.kind || '').trim().toLowerCase() === 'human';
                const nameTxt = itIsHuman
                  ? resolvePeerDisplayName(it.assignee_person_id || it.assignee?.display_name || '', it)
                  : resolvePeerDisplayName(it.assignee?.display_name || it.assignee?.peer_id || '', it);
                const assigneeRefAttr = (openRefFn && itIsHuman && it.assignee_person_id)
                  ? ` data-ref="person:${esc(String(it.assignee_person_id))}"`
                  : ((openRefFn && !itIsHuman && (it.assignee?.host_id || it.host_id)) ? ` data-ref="device:${esc(String(it.assignee?.host_id || it.host_id))}"` : '');
                return `
                  <div class="inf-item ${isSel ? 'selected' : ''}" data-inf-item="${esc(it.id)}">
                    <div class="inf-line1">
                      <span class="inf-pr-num tabular-nums"${prRefAttr}>${hasOwnPr ? `#${it.pr_number}` : 'PR 없음'}</span>
                      <span class="inf-pr-title" title="${esc(it.title)}">${esc(it.title)}</span>
                      <span class="inf-mob-risk">${dangerPill}</span>
                      <span class="inf-copy-bar">
                        <button type="button" class="inf-copy-btn" data-inf-copy="${esc(copyRef)}" title="PR/브랜치 복사" aria-label="PR 번호 또는 브랜치 복사">⧉</button>
                        ${shaShort ? `<button type="button" class="inf-copy-btn" data-inf-copy="${esc(shaShort)}" title="커밋 SHA 복사" aria-label="커밋 SHA 복사">${esc(shaShort)}</button>` : ''}
                        ${ghPrUrl ? `<a class="inf-copy-btn" href="${esc(ghPrUrl)}" target="_blank" rel="noopener noreferrer" title="GitHub에서 병합하기" aria-label="GitHub에서 PR 열기" onclick="event.stopPropagation()">↗ GH</a>` : ''}
                      </span>
                    </div>
                    ${hasGlance ? `
                    <div class="inf-pr-glance">
                      ${prSummaryLine ? `<span class="inf-pr-summary" title="${esc(prSummaryLine)}">${esc(prSummaryLine)}</span>` : ''}
                      <span class="inf-pr-quick">${diffPill}${failCheckPill}${issuePill}</span>
                    </div>` : ''}
                    <div class="inf-line2">
                      ${it.area_name ? `<span${areaRefAttr}>${esc(it.area_name)}</span> · ` : ''}
                      <span${assigneeRefAttr}>${itIsHuman ? '<span class="badge pt-human-badge">사람</span> ' : (it.assignee?.active_now && !it.device_silent ? '<span class="dot ok pulse"></span> ' : '')}${esc(nameTxt || '-')}${!itIsHuman && it.device_silent ? ` <span class="badge warn" title="${esc(taskStuckReasonKo(it))}">신호 없음</span>` : ''}</span>
                      <span class="inf-mob-verifier">· ${esc(verifierLabel)}</span>
                      <span class="inf-mob-ci">${ciPill}</span>
                      ${showStackPill ? `<span class="stack-pill tabular-nums">Stack ${it.stack.position}/${it.stack.total}${it.stack.position < it.stack.total ? ` → ${it.stack.position + 1}/${it.stack.total}` : ''}</span>` : ''}
                    </div>
                    <div class="inf-mob-progress" aria-label="단계 ${stMeta.idx}/6 ${esc(stMeta.label)}">
                      <span class="inf-mob-dots">${dotsHtml}</span>
                      <span class="inf-mob-stage-lbl tone-${stMeta.tone}">${esc(stMeta.label)}</span>
                      ${hasItemForecast ? `<span class="inf-mob-eta tabular-nums">+${itemForecastMin}m</span>` : ''}
                      <button type="button" class="btn xs ${mergeReady ? 'emerald' : (it.need_you || ciFail || blockedOnly ? 'danger' : 'primary')} inf-mob-cta" data-inf-jump="${esc(it.id)}">${mergeReady ? '병합 확인' : (it.need_you ? '확인하기' : (ciFail ? '실패 확인' : (blockedOnly ? '막힘 확인' : '상세')))}</button>
                    </div>
                    <div class="inf-line3" style="display:flex;gap:4px;flex-wrap:wrap;align-items:center">${ciPill}${verifierPill}${dangerPill}${deltaPill}${badgeHtml}</div>
                  </div>
                `;
              }).join('')}
            `;
          }).join('')}
        </div>
        <div class="inf-splitter" id="infSplitter" role="separator" aria-orientation="vertical" aria-label="PR 목록과 타임라인 너비 조절 (드래그, 더블클릭 초기화)" title="드래그하여 좌우 영역 크기 조절 (더블클릭 시 48% 초기화)"></div>
        <div class="inf-right" id="infRightScroll">
          <div class="gantt-now" style="left:${nowPct}%"><span class="gantt-now-lbl">NOW</span></div>
          ${sections.map(sec => {
            const collapsed = state.inflightCollapsed.has(sec.key);
            const items = sec.items || [];
            return `
              <div class="inf-rail-sec-spacer"></div>
              ${collapsed ? '' : items.map(it => {
                let lastForecastRight = 0;
                const segs = (it.rail || []).map(seg => {
                  const l = pctPos(seg.start_ms);
                  const r = pctPos(seg.end_ms);
                  const w = seg.forecast ? Math.max(2, r - l) : Math.max(1.8, r - l);
                  if (seg.forecast) lastForecastRight = Math.max(lastForecastRight, l + w);
                  const durMin = Math.max(1, Math.round((seg.duration_ms || 0) / 60000));
                  const lbl = seg.forecast ? (w >= 4.5 ? `+${durMin}m` : '') : (w > 18 ? seg.label : '');
                  return `<div class="rail-seg kind-${esc(seg.kind)} ${seg.forecast ? 'forecast' : ''}" style="left:${l}%;width:${w}%" title="${esc(seg.label)} (${durMin}m)">${esc(lbl)}</div>`;
                }).join('');
                const liveLbl = (hasValidForecastMin(it.forecast_live_in_min) && lastForecastRight > 0 && lastForecastRight < 84)
                  ? `<span class="rail-forecast-lbl" style="left:${(lastForecastRight + 1.4).toFixed(1)}%">예상 +${Number(it.forecast_live_in_min)}m</span>`
                  : '';
                const act = it.agent_activity;
                const actHtml = act ? `<div class="agent-act-line" style="left:${pctPos(act.start_ms)}%;width:${Math.max(2, pctPos(act.end_ms) - pctPos(act.start_ms))}%"></div>` : '';
                return `<div class="inf-rail-row" data-inf-item="${esc(it.id)}" style="cursor:pointer"><div class="rail-track">${segs}${liveLbl}</div>${actHtml}</div>`;
              }).join('')}
            `;
          }).join('')}
        </div>
      </div>
    `;

    const runInflightGithubSync = async () => {
      const targetPid = activeProjectIdFallback();
      if (!targetPid) {
        toast('프로젝트를 선택하세요.', 'err');
        return false;
      }
      try {
        const r = await api(`/api/projects/${encodeURIComponent(targetPid)}/sync-github`, { method: 'POST', body: '{}' });
        const errCount = Array.isArray(r?.errors) ? r.errors.length : 0;
        const syncErr = r?.sync_error ? String(r.sync_error).trim() : '';
        const succeeded = r?.ok !== false && !syncErr;
        if (!succeeded) {
          const detail = syncErr || (errCount > 0 ? `오류 ${errCount}건` : '알 수 없는 오류');
          toast(`GitHub 동기화 실패: ${detail}`, 'err');
        } else {
          state._lastGhSyncAt = Date.now();
          toast(`GitHub 동기화 완료 (${r?.synced_areas || 0}개 영역)`, 'ok');
        }
        await refreshAll();
        return succeeded;
      } catch (err) {
        toast(err.message, 'err');
        return false;
      }
    };
    el.querySelector('#btnRefreshInflight').addEventListener('click', refreshAll);
    el.querySelector('#btnInfSyncGh')?.addEventListener('click', async e => {
      const b = e.currentTarget;
      b.disabled = true; b.textContent = '⟳ 동기화 중...';
      try { await runInflightGithubSync(); } finally { b.disabled = false; renderInflightView(el); }
    });
    el.querySelector('#btnInfExpandAll')?.addEventListener('click', () => { state.inflightCollapsed.clear(); renderInflightView(el); });
    el.querySelector('#btnInfCollapseAll')?.addEventListener('click', () => { rawSections.forEach(s => state.inflightCollapsed.add(s.key)); renderInflightView(el); });
    el.querySelector('#btnInfOneWay')?.addEventListener('click', () => { state.infOneWayOnly = !state.infOneWayOnly; renderInflightView(el); });
    // UXP-04: PR·배포 행 간격·높이 조절 & 좌우 드래그 스플리터 & 스크롤 동기화
    const infWrapEl = el.querySelector('#infBoardWrap');
    el.querySelectorAll('#infDensitySwitch [data-inf-density]').forEach(btn => btn.addEventListener('click', () => {
      const dens = btn.dataset.infDensity || 'normal';
      try { localStorage.setItem('pt.inf.density', dens); } catch {}
      if (infWrapEl) infWrapEl.setAttribute('data-inf-density', dens);
      el.querySelectorAll('#infDensitySwitch [data-inf-density]').forEach(b => b.classList.toggle('active', b === btn));
    }));
    const infSplitEl = el.querySelector('#infSplitter');
    if (infWrapEl && infSplitEl) {
      infSplitEl.addEventListener('pointerdown', ev => {
        if (isMobileViewport()) return;
        ev.preventDefault();
        infSplitEl.classList.add('dragging');
        try { infSplitEl.setPointerCapture(ev.pointerId); } catch {}
        const rect = infWrapEl.getBoundingClientRect();
        let done = false;
        const onMove = mv => {
          if (mv.pointerId !== ev.pointerId) return;
          const pct = Math.max(26, Math.min(76, Math.round(((mv.clientX - rect.left) / Math.max(1, rect.width)) * 100)));
          infWrapEl.style.setProperty('--inf-split', `${pct}%`);
        };
        const cleanup = () => {
          if (done) return;
          done = true;
          window.removeEventListener('pointermove', onMove);
          window.removeEventListener('pointerup', onUp);
          window.removeEventListener('pointercancel', onCancel);
          infSplitEl.removeEventListener('lostpointercapture', onLostCapture);
          infSplitEl.classList.remove('dragging');
        };
        const finish = () => {
          if (done) return;
          cleanup();
          const cur = parseFloat(infWrapEl.style.getPropertyValue('--inf-split')) || 48;
          try { localStorage.setItem('pt.inf.splitPct', String(Math.round(cur))); } catch {}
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
        infSplitEl.addEventListener('lostpointercapture', onLostCapture);
      });
      infSplitEl.addEventListener('dblclick', () => {
        infWrapEl.style.setProperty('--inf-split', '48%');
        try { localStorage.removeItem('pt.inf.splitPct'); } catch {}
        toast('PR·배포 좌우 비율을 기본값(48%)으로 초기화했습니다.', 'info');
      });
    }
    const infL = el.querySelector('#infLeftScroll');
    const infR = el.querySelector('#infRightScroll');
    if (infL && infR) {
      let syncingInf = false;
      infL.addEventListener('scroll', () => { if (syncingInf) return; syncingInf = true; infR.scrollTop = infL.scrollTop; syncingInf = false; }, { passive: true });
      infR.addEventListener('scroll', () => { if (syncingInf) return; syncingInf = true; infL.scrollTop = infR.scrollTop; syncingInf = false; }, { passive: true });
    }
    el.querySelector('#btnMobInfOneWay')?.addEventListener('click', () => { state.infOneWayOnly = !state.infOneWayOnly; triggerMobHaptic(); renderInflightView(el); });
    el.querySelector('#btnMobInfSync')?.addEventListener('click', async e => {
      const b = e.currentTarget;
      b.disabled = true; b.textContent = '⟳ 동기화...';
      try { await runInflightGithubSync(); } finally { b.disabled = false; renderInflightView(el); }
    });
    el.querySelectorAll('[data-inf-stage]').forEach(b => b.addEventListener('click', () => {
      const st = b.dataset.infStage;
      state.infStageFilter = state.infStageFilter === st && st !== 'all' ? 'all' : st;
      syncUrlHashState();
      renderInflightView(el);
    }));
    el.querySelectorAll('[data-inf-copy]').forEach(b => b.addEventListener('click', async e => {
      e.stopPropagation();
      const txt = b.dataset.infCopy || '';
      try { await navigator.clipboard.writeText(txt); toast(`복사됨: ${txt}`, 'ok'); }
      catch { toast(txt, 'info'); }
    }));
    el.querySelectorAll('[data-inf-jump]').forEach(b => b.addEventListener('click', e => {
      const found = allItems.find(x => x.id === b.dataset.infJump);
      if (found) {
        e.preventDefault();
        const refId = String(found.id || found.pr_number || '');
        if (openRefFn && refId) openRefFn({ kind: 'pr', id: refId });
        else { openInflightInspector(found); renderInflightView(el); }
      }
    }));
    el.querySelectorAll('[data-inf-sec]').forEach(h => h.addEventListener('click', () => {
      const k = h.dataset.infSec;
      if (state.inflightCollapsed.has(k)) state.inflightCollapsed.delete(k);
      else state.inflightCollapsed.add(k);
      renderInflightView(el);
    }));
    el.querySelectorAll('[data-inf-item]').forEach(row => row.addEventListener('click', e => {
      if (e.target.closest('button, a')) return;
      const refEl = e.target.closest('[data-ref]');
      if (refEl && openRefFn) {
        const rawRef = String(refEl.dataset.ref || '').trim();
        const colonIdx = rawRef.indexOf(':');
        if (colonIdx > 0) {
          const kind = rawRef.slice(0, colonIdx).trim();
          const id = rawRef.slice(colonIdx + 1).trim();
          if (kind && id) {
            e.stopPropagation();
            openRefFn({ kind, id });
            return;
          }
        }
      }
      const id = row.dataset.infItem;
      let found = null;
      for (const s of sections) {
        found = (s.items || []).find(x => x.id === id);
        if (found) break;
      }
      if (found) {
        e.preventDefault();
        const refId = String(found.id || found.pr_number || '');
        if (openRefFn && refId) openRefFn({ kind: 'pr', id: refId });
        else { openInflightInspector(found); renderInflightView(el); }
      }
    }));
    bindAllViewBackBar(el);
  }
