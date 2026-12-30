
  // =========================================================
  // 온보딩 홈 (Get Started: 역할 위저드 · 준비 상태 · 5단계 체크리스트 · 한 줄 초안)
  // =========================================================
  const ONBOARDING_ROLES = {
    solo: {
      label: '혼자 시작 (1대)',
      icon: icoSvg('laptop'),
      recommended: ['project', 'device', 'task'],
      banner: '1인 워크스페이스 추천: 프로젝트 1개 연결 → 무설치 MCP 1줄 등록 → 첫 과제 1건으로 바로 시작하세요.'
    },
    team: {
      label: '멀티 머신 팀 (2~3대)',
      icon: icoSvg('network'),
      recommended: ['project', 'device', 'area', 'task'],
      banner: '멀티 머신 팀 추천: Mac·Linux·Windows 에이전트를 연결한 뒤 영역(Area) 경계를 승인해 충돌 없는 병렬 개발을 여세요.'
    },
    ops: {
      label: '운영 서버 배포',
      icon: icoSvg('shield'),
      recommended: ['project', 'device', 'area', 'approval'],
      banner: '운영 배포 추천: 인증·Blind E2EE 릴레이 상태를 점검하고 DB·보안·배포 승인 필수 변경 규칙(ADR)을 먼저 확인하세요.'
    }
  };

  const ONBOARDING_EXAMPLES = [
    { id: 'bug', label: '버그 수정', text: '로그인 세션 만료 후 401 반복 버그를 재현 테스트와 함께 수정해줘' },
    { id: 'feat', label: '신규 기능', text: '웹 대시보드에 주간 진척률 요약 카드와 단위 테스트를 추가해줘' },
    { id: 'sec', label: '보안 검토', text: '결제 API 웹훅 서명 검증 및 보안 감사를 수행하고 확인 스레드를 열어줘' },
    { id: 'deploy', label: '배포 자동화', text: '릴리즈 파이프라인 자동 빌드 및 배포 전 헬스체크 스크립트를 점검해줘' }
  ];

  const OB_PRIORITY_LABELS = { P0: '가장 급함', P1: '보통', P2: '천천히' };

  function computeOnboardingModel() {
    const projs = state.projects || [];
    const devs = state.devices || [];
    const devCounts = summarizeDevicePresence(devs);
    const onlineDevs = devCounts.online;
    const totalLiveDevs = devCounts.total;
    const areas = state.areas || [];
    const approvedAreas = areas.filter(a => a.status === 'approved' || a.approved_by);
    const totalTasks = projs.reduce((acc, p) => acc + ((p.summary && p.summary.task_total) || 0), 0) || (state.tasks || []).length;
    const totalMs = projs.reduce((acc, p) => acc + ((p.summary && p.summary.milestone_count) || 0), 0) || (state.overview?.milestones || []).length;
    const threads = state.threads || [];
    let adrChecked = false;
    try { adrChecked = localStorage.getItem('pt.onboarding.adrChecked') === '1'; } catch {}

    const steps = [
      {
        id: 'project',
        estMin: 1,
        title: '첫 프로젝트 연결',
        done: projs.length > 0,
        subDone: `${projs.length}개 프로젝트 연결됨`,
        subTodo: 'GitHub 저장소 또는 로컬 워크스페이스 프로젝트를 등록하세요',
        whyGuide: '프로젝트를 등록하면 저장소 브랜치·TODO·마일스톤이 하나의 관제 기준선으로 묶여 모든 에이전트가 같은 목표를 바라봅니다.',
        cta: '프로젝트 등록',
        secLabel: '단축키 보기',
      },
      {
        id: 'device',
        estMin: 2,
        title: '에이전트 · 장치 연결 (MCP / 리포터)',
        done: totalLiveDevs > 0,
        subDone: `${onlineDevs}/${totalLiveDevs}대 장치 온라인${devCounts.quiet > 0 ? ` · 조용한 장치 ${devCounts.quiet}` : ''}`,
        subTodo: 'Claude Code · Codex · Cursor · Windsurf를 1줄 무설치 MCP 또는 리포터로 연결하세요',
        whyGuide: '무설치 MCP URL + 토큰 1줄만 붙여넣으면 별도 데몬 없이도 에이전트가 과제를 조회·수임하고 하트비트와 증빙을 자동 보고합니다.',
        cta: '무설치 MCP 연결',
        secLabel: '팀원·장치 열기',
      },
      {
        id: 'area',
        estMin: 1,
        title: '작업 영역(Area) 경계 승인',
        done: approvedAreas.length > 0,
        subDone: `${approvedAreas.length}/${areas.length}개 영역 경계 승인됨`,
        subTodo: '에이전트가 동시에 작업해도 충돌하지 않도록 수정 경로 경계를 승인하세요',
        whyGuide: '각 에이전트에게 허용된 디렉터리(glob) 경계를 승인해 두면 병렬 PR 충돌과 의도치 않은 타 모듈 수정을 사전에 차단할 수 있습니다.',
        cta: '영역·브랜치 설정',
        secLabel: '새 영역 제안',
      },
      {
        id: 'task',
        estMin: 1,
        title: '첫 마일스톤 · 과제 생성',
        done: totalTasks > 0,
        subDone: `마일스톤 ${totalMs}개 · 과제 ${totalTasks}건 운영 중`,
        subTodo: '우측 초안 입력창에서 첫 할일을 한 줄로 바로 만들어 보세요',
        whyGuide: '과제를 등록하면 에이전트가 next_task로 즉시 수임하고 Lease(작업 임대)와 증빙(Evidence)으로 진행 상태를 투명하게 남깁니다.',
        cta: '새 과제 만들기',
        secLabel: '할일 보드 열기',
      },
      {
        id: 'approval',
        estMin: 1,
        title: '승인 · 결정 규칙(ADR) 확인',
        done: threads.length > 0 || adrChecked,
        subDone: threads.length > 0 ? `결정·ADR ${threads.length}건 기록됨` : '승인 규칙 확인 완료',
        subTodo: 'DB·보안·배포 같은 승인 필수 변경 전 사람 승인을 거치는 회의실 흐름을 확인하세요',
        whyGuide: '되돌리기 쉬운 작업은 에이전트가 자율 진행하고, DB·보안·배포 같은 승인 필수 변경만 사람 승인(ADR)을 받도록 경계를 나눕니다.',
        cta: '승인·회의실 확인',
        secLabel: '확인 처리',
      },
    ];
    const doneCount = steps.filter(s => s.done).length;
    const firstTodoIdx = steps.findIndex(s => !s.done);
    const remainingMin = steps.reduce((acc, s) => acc + (s.done ? 0 : s.estMin), 0);
    return { steps, doneCount, total: steps.length, pct: Math.round((doneCount / steps.length) * 100), firstTodoIdx, remainingMin };
  }

  function analyzeQuickDraft(rawText) {
    const text = String(rawText || '').trim();
    const lower = text.toLowerCase();
    const pid = activeProjectIdFallback();
    const proj = (state.projects || []).find(p => p.project_id === pid) || (state.projects || [])[0] || null;
    const projAreas = (state.areas || []).filter(a => !proj || !a.project_id || a.project_id === proj.project_id);
    const msList = (state.overview?.milestones || []).filter(m => !proj || !m.project_id || m.project_id === proj.project_id);

    const priority = Object.prototype.hasOwnProperty.call(OB_PRIORITY_LABELS, state.obDraftPriority)
      ? state.obDraftPriority
      : 'P1';

    let matchedArea = projAreas[0] || (state.areas || [])[0] || null;
    if (text && projAreas.length) {
      const hints = [
        { kw: /(ui|ux|화면|웹|프론트|다크|버튼|모달|css|html|frontend|web)/i, names: ['web', 'frontend', 'ui', 'product'] },
        { kw: /(api|서버|백엔드|인증|mcp|릴레이|server|backend|relay|auth)/i, names: ['server', 'api', 'core', 'broker'] },
        { kw: /(리포터|에이전트|워커|reporter|agent|bridge)/i, names: ['reporter', 'bridge', 'agent'] },
        { kw: /(문서|가이드|readme|docs|노트)/i, names: ['docs', 'shared'] },
        { kw: /(배포|도커|스크립트|ci|테스트|deploy|script|test|infra)/i, names: ['scripts', 'infra', 'ci', 'tests', 'release'] },
      ];
      for (const h of hints) {
        if (h.kw.test(lower)) {
          const found = projAreas.find(a => h.names.includes(String(a.name || '').toLowerCase()));
          if (found) { matchedArea = found; break; }
        }
      }
      const direct = projAreas.find(a => a.name && lower.includes(String(a.name).toLowerCase()));
      if (direct) matchedArea = direct;
    }

    const activeMs = msList.find(m => m.status === 'active') || msList[0] || null;
    return { text, proj, area: matchedArea, milestone: activeMs, priority };
  }

  function openOnboardingHome() {
    state.onboardingOpen = true;
    try { localStorage.removeItem('pt.onboarding.skipped'); } catch {}
    if (state.tab !== 'portfolio') {
      switchTab('portfolio');
      return;
    }
    renderMainView();
  }

  function buildReadinessPillsHtml() {
    const hs = state.healthSnap;
    const engTxt = hs ? (hs.ok ? `엔진 ${hs.engine || 'rust'}${hs.version ? ` v${hs.version}` : ''} (${hs.latencyMs}ms)` : `API 확인 필요`) : '엔진 확인 중...';
    const engCls = hs ? (hs.ok ? 'ok' : 'danger') : 'info';
    const authMode = state.auth?.auth_mode || 'none';
    const authTxt = authMode === 'none' ? '인증: 로컬 무인증' : (authMode === 'both' ? '인증: ID/PW + CF' : (authMode === 'password' ? '인증: ID/PW' : '인증: CF Access'));
    const authCls = authMode === 'none' ? 'warn' : 'ok';
    const rel = hs && hs.relay ? hs.relay : null;
    const relTxt = rel ? (rel.connected ? 'E2EE 릴레이: 연결됨' : 'E2EE 릴레이: 대기 중') : 'E2EE 릴레이: 미사용';
    const relCls = rel ? (rel.connected ? 'ok' : 'warn') : '';
    const sseTxt = state.sseConnected ? 'SSE: LIVE' : 'SSE: HTTP 폴링';
    const sseCls = state.sseConnected ? 'ok' : 'warn';
    const devs = state.devices || [];
    const devCounts = summarizeDevicePresence(devs);
    const onlineDevs = devCounts.online;
    const devTxt = `장치: ${onlineDevs}/${devCounts.total} 온라인${devCounts.quiet > 0 ? ` · 조용한 장치 ${devCounts.quiet}` : ''}`;
    const devCls = onlineDevs > 0 ? (devCounts.quiet > 0 ? 'warn' : 'ok') : (devCounts.total > 0 ? 'warn' : 'info');
    return `
      <span class="ob-ready-pill ${engCls}"><span class="dot ${engCls === 'ok' ? 'ok' : engCls === 'danger' ? 'danger' : ''}" aria-hidden="true"></span>${esc(engTxt)}</span>
      <span class="ob-ready-pill ${authCls}">${esc(authTxt)}</span>
      <span class="ob-ready-pill ${relCls}">${esc(relTxt)}</span>
      <span class="ob-ready-pill ${sseCls}">${esc(sseTxt)}</span>
      <span class="ob-ready-pill ${devCls}">${esc(devTxt)}</span>`;
  }

  function renderOnboardingHome(el) {
    const model = computeOnboardingModel();
    if (!ONBOARDING_ROLES[state.obRole]) state.obRole = 'solo';
    const activeRole = ONBOARDING_ROLES[state.obRole];
    if (state.obExpandedStep === undefined || state.obExpandedStep === null) {
      state.obExpandedStep = model.firstTodoIdx >= 0 ? model.steps[model.firstTodoIdx].id : model.steps[0].id;
    }
    const draftVal = state.obDraftText || '';
    const draft = analyzeQuickDraft(draftVal);
    const rawUser = String(state.auth?.user || '').trim();
    const displayUser = (rawUser && rawUser !== 'local') ? rawUser.split('@')[0] : '';
    const greetName = displayUser ? `, ${displayUser}` : '';
    const allDone = model.doneCount === model.total;

    const checkSvg = `<svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="3" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><polyline points="20 6 9 17 4 12"/></svg>`;

    el.innerHTML = `
      <div class="ob-shell">
        <div class="ob-hero">
          <div>
            <h2>peers-team에 오신 것을 환영합니다${esc(greetName)}</h2>
            <p>대부분의 팀은 5분 안에 첫 AI 에이전트를 연결하고 충돌 없는 병렬 작업을 시작합니다.</p>
          </div>
          <div class="ob-hero-actions">
            <span class="ob-kbd-hint" aria-hidden="true"><span class="kbd-cap">1-5</span> 단계 선택 · <span class="kbd-cap">Esc</span> 포트폴리오</span>
            <button type="button" class="btn sm" id="btnObOpenGuide">${icoSvg('book')} 매뉴얼 · 자가 진단</button>
            <button type="button" class="btn sm" id="btnObShortcuts">? 단축키</button>
            <button type="button" class="btn sm ghost" id="btnObSkip">${state.projects.length ? '포트폴리오로 돌아가기' : '설정 건너뛰기'}</button>
          </div>
        </div>

        <div class="ob-role-bar" role="region" aria-label="시작 역할 및 목적 선택">
          <div class="ob-role-pills" role="group" aria-label="시작 목적 선택">
            ${Object.entries(ONBOARDING_ROLES).map(([key, r]) => `
              <button type="button" class="ob-role-pill" data-ob-role="${key}" aria-pressed="${state.obRole === key ? 'true' : 'false'}">
                <span aria-hidden="true">${r.icon}</span><span>${esc(r.label)}</span>
              </button>
            `).join('')}
          </div>
          <div class="ob-role-banner" id="obRoleBanner" aria-live="polite">
            <b>추천 경로:</b> <span>${esc(activeRole.banner)}</span>
          </div>
        </div>

        <div class="ob-readiness-strip" id="obReadinessStrip" role="region" aria-label="환경 준비 상태">
          <div class="ob-ready-pills" id="obReadyPills">${buildReadinessPillsHtml()}</div>
          <button type="button" class="btn xs" id="btnObDoctorQuick">${icoSvg('stethoscope')} 자가 진단</button>
        </div>

        <div class="ob-top-grid">
          <section class="ob-card" aria-label="워크스페이스 초기 설정 체크리스트">
            <div class="ob-card-head">
              <div class="ob-card-head-row">
                <span class="ob-card-title">워크스페이스 설정</span>
                <div class="ob-card-meta-right">
                  <span class="ob-est-total">${allDone ? `${icoSvg('party')} 모두 완료!` : `남은 예상 약 ${model.remainingMin}분`}</span>
                  <span class="ob-card-count">${model.doneCount} / ${model.total}</span>
                </div>
              </div>
              <div class="ob-progress-track" role="progressbar" aria-valuenow="${model.doneCount}" aria-valuemin="0" aria-valuemax="${model.total}" aria-label="워크스페이스 설정 진행률">
                <div class="ob-progress-fill" style="width:${model.pct}%"></div>
              </div>
            </div>
            ${allDone ? `
              <div class="ob-celebrate" role="status" aria-live="polite">
                <div class="ob-celebrate-txt">
                  <b>${icoSvg('party')} 5/5 워크스페이스 초기 설정 완료!</b>
                  <span>이제 포트폴리오와 할일 보드에서 멀티 에이전트 병렬 작업을 지휘할 수 있습니다.</span>
                </div>
                <button type="button" class="btn sm emerald" id="btnObGoDashboard">대시보드로 바로가기 →</button>
              </div>
            ` : ''}
            <div class="ob-step-list">
              ${model.steps.map((st, idx) => {
                const isAct = state.obExpandedStep === st.id;
                const isRec = activeRole.recommended.includes(st.id);
                const whyOpen = state.obStepGuideOpen === st.id;
                return `
                  <div class="ob-step ${st.done ? 'is-done' : ''} ${isAct ? 'is-active' : ''} ${isRec ? 'is-rec' : ''}" data-ob-step="${st.id}" data-ob-step-num="${idx + 1}" role="button" tabindex="0" aria-expanded="${isAct ? 'true' : 'false'}">
                    <span class="ob-step-ico" aria-hidden="true">${st.done ? checkSvg : ''}</span>
                    <div class="ob-step-body">
                      <div class="ob-step-title-row">
                        <div class="ob-step-title"><span class="ob-step-num">${idx + 1}.</span>${esc(st.title)}</div>
                        <div class="ob-step-badges">
                          ${isRec && !st.done ? '<span class="ob-rec-badge">추천</span>' : ''}
                          <span class="ob-est-badge">~${st.estMin}분</span>
                        </div>
                      </div>
                      <div class="ob-step-sub">${esc(st.done ? st.subDone : st.subTodo)}</div>
                      <div class="ob-why-row">
                        <button type="button" class="ob-why-btn" data-ob-why="${st.id}" aria-expanded="${whyOpen ? 'true' : 'false'}" aria-controls="obWhyPanel_${st.id}">
                          <span aria-hidden="true">${whyOpen ? '▾' : '▸'}</span> 왜 필요한가요? · 30초 가이드
                        </button>
                        <div class="ob-why-panel" id="obWhyPanel_${st.id}" ${whyOpen ? '' : 'hidden'}>
                          <b>30초 요약:</b> ${esc(st.whyGuide)}
                        </div>
                      </div>
                      ${isAct ? `
                        <div class="ob-step-cta">
                          <button type="button" class="btn sm primary" data-ob-act="${st.id}">${esc(st.cta)}</button>
                          <button type="button" class="ob-link-btn" data-ob-sec="${st.id}">${esc(st.secLabel)}</button>
                        </div>
                      ` : ''}
                    </div>
                  </div>`;
              }).join('')}
            </div>
          </section>

          <section class="ob-card" aria-label="한 줄 과제 초안 작성기">
            <div class="ob-composer">
              <div class="ob-comp-head">
                <span aria-hidden="true">${icoSvg('sparkle')}</span>
                <span>할 일을 한 줄로 적으면 초안을 바로 구성합니다</span>
              </div>
              <div>
                <label class="ob-comp-lbl" for="obDraftInput">에이전트에게 어떤 작업을 맡길까요?</label>
                <div class="ob-ex-bar" role="group" aria-label="빠른 예시 프롬프트">
                  ${ONBOARDING_EXAMPLES.map(ex => `
                    <button type="button" class="ob-ex-pill" data-ob-example="${ex.id}" aria-pressed="${draftVal === ex.text ? 'true' : 'false'}">${esc(ex.label)}</button>
                  `).join('')}
                </div>
                <div class="ob-textarea-box">
                  <textarea id="obDraftInput" maxlength="500" placeholder="예: 로그인 세션 만료 후 401 반복 버그를 수정해줘">${esc(draftVal)}</textarea>
                  <div class="ob-textarea-foot">
                    <span>영역만 참고로 맞추고, 급함 정도는 직접 고르세요</span>
                    <span id="obDraftCount">${draftVal.length} / 500</span>
                  </div>
                </div>
              </div>
              <div>
                <div class="ob-chips-lbl" id="obDraftPrioLabel">중요도 직접 선택 (기본: 보통)</div>
                <div class="ob-ex-bar" role="group" aria-labelledby="obDraftPrioLabel">
                  ${Object.entries(OB_PRIORITY_LABELS).map(([code, lbl]) => `
                    <button type="button" class="ob-ex-pill" data-ob-prio="${code}" aria-pressed="${draft.priority === code ? 'true' : 'false'}">${esc(lbl)} (${code})</button>
                  `).join('')}
                </div>
              </div>
              <div>
                <div class="ob-chips-lbl">등록될 항목</div>
                <div class="ob-chips-wrap" id="obDraftChips">
                  <span class="ob-chip">프로젝트 · ${esc(draft.proj ? draft.proj.name : '등록 필요')}</span>
                  <span class="ob-chip">영역 · ${esc(draft.area ? draft.area.name : '기본 영역')}</span>
                  <span class="ob-chip indigo">중요도 · ${esc(OB_PRIORITY_LABELS[draft.priority] || '보통')} (${esc(draft.priority)})</span>
                  ${draft.milestone ? `<span class="ob-chip">마일스톤 · ${esc(truncText(draft.milestone.title || draft.milestone.milestone_id, 24))}</span>` : ''}
                </div>
              </div>
              <div class="ob-inline-msg" id="obDraftMsg" role="status" aria-live="polite"></div>
              <div class="ob-comp-foot">
                <button type="button" class="btn primary" id="btnObDraftSubmit">${icoSvg('sparkle')} 이 과제 바로 등록</button>
                <span class="ob-comp-note">등록 후에도 인스펙터에서 언제든 수정할 수 있습니다</span>
              </div>
            </div>
          </section>
        </div>
      </div>
    `;

    // 비동기 /health 조회 후 준비 상태 스트립만 부분 갱신 (입력 포커스 유지)
    fetchHealthSnap(false).then(() => {
      const pillsEl = el.querySelector('#obReadyPills');
      if (pillsEl && pillsEl.isConnected) pillsEl.innerHTML = buildReadinessPillsHtml();
    }).catch(() => {});

    el.querySelector('#btnObOpenGuide')?.addEventListener('click', () => openGuideModal('quickstart'));
    el.querySelector('#btnObDoctorQuick')?.addEventListener('click', () => openGuideModal('doctor'));
    el.querySelector('#btnObShortcuts')?.addEventListener('click', () => openShortcutCheatsheet());
    el.querySelector('#btnObGoDashboard')?.addEventListener('click', () => {
      state.onboardingOpen = false;
      try { localStorage.setItem('pt.onboarding.skipped', '1'); } catch {}
      renderPortfolioView(el);
    });
    el.querySelector('#btnObSkip')?.addEventListener('click', () => {
      state.onboardingOpen = false;
      try { localStorage.setItem('pt.onboarding.skipped', '1'); } catch {}
      renderPortfolioView(el);
    });

    el.querySelectorAll('[data-ob-role]').forEach(btn => btn.addEventListener('click', () => {
      const roleKey = btn.dataset.obRole;
      if (!ONBOARDING_ROLES[roleKey]) return;
      state.obRole = roleKey;
      try { localStorage.setItem('pt.onboarding.role', roleKey); } catch {}
      renderOnboardingHome(el);
    }));

    el.querySelectorAll('[data-ob-why]').forEach(btn => btn.addEventListener('click', e => {
      e.stopPropagation();
      const stepId = btn.dataset.obWhy;
      const opening = state.obStepGuideOpen !== stepId;
      state.obStepGuideOpen = opening ? stepId : null;
      el.querySelectorAll('[data-ob-why]').forEach(other => {
        const sid = other.dataset.obWhy;
        const isOpen = state.obStepGuideOpen === sid;
        other.setAttribute('aria-expanded', isOpen ? 'true' : 'false');
        const ico = other.querySelector('span[aria-hidden="true"]');
        if (ico) ico.textContent = isOpen ? '▾' : '▸';
        const panel = el.querySelector(`#obWhyPanel_${sid}`);
        if (panel) panel.hidden = !isOpen;
      });
    }));

    el.querySelectorAll('[data-ob-step]').forEach(row => {
      const pick = e => {
        if (e.target.closest('button')) return;
        state.obExpandedStep = row.dataset.obStep;
        renderOnboardingHome(el);
      };
      row.addEventListener('click', pick);
      row.addEventListener('keydown', e => {
        const ime = (typeof isImeComposing === "function") ? isImeComposing(e) : Boolean(e && (e.isComposing || e.keyCode === 229 || e.which === 229));
        if (ime) return;
        if (e.target.closest('button')) return;
        if (e.key === 'Enter' || e.key === ' ') { e.preventDefault(); pick(e); }
      });
    });

    el.querySelectorAll('[data-ob-act]').forEach(btn => btn.addEventListener('click', async e => {
      e.stopPropagation();
      const act = btn.dataset.obAct;
      if (act === 'project') openProjectModal(null);
      else if (act === 'device') openAddDeviceModal();
      else if (act === 'area') { state.onboardingOpen = false; await switchTab('areas'); }
      else if (act === 'task') openAddTaskModal(null);
      else if (act === 'approval') {
        try { localStorage.setItem('pt.onboarding.adrChecked', '1'); } catch {}
        state.onboardingOpen = false;
        await switchTab('threads');
      }
    }));

    el.querySelectorAll('[data-ob-sec]').forEach(btn => btn.addEventListener('click', async e => {
      e.stopPropagation();
      const act = btn.dataset.obSec;
      if (act === 'project') openShortcutCheatsheet();
      else if (act === 'device') { state.onboardingOpen = false; await switchTab('devices'); }
      else if (act === 'area') openAddAreaModal();
      else if (act === 'task') { state.onboardingOpen = false; await switchTab('tasks'); }
      else if (act === 'approval') {
        try { localStorage.setItem('pt.onboarding.adrChecked', '1'); } catch {}
        toast('승인 규칙 확인 완료로 표시했습니다.', 'ok');
        renderOnboardingHome(el);
      }
    }));

    const draftInp = el.querySelector('#obDraftInput');
    const draftCnt = el.querySelector('#obDraftCount');
    const draftChips = el.querySelector('#obDraftChips');
    const draftMsg = el.querySelector('#obDraftMsg');
    function refreshDraftChips() {
      const d = analyzeQuickDraft(draftInp ? draftInp.value : '');
      if (draftChips) {
        draftChips.innerHTML = `
          <span class="ob-chip">프로젝트 · ${esc(d.proj ? d.proj.name : '등록 필요')}</span>
          <span class="ob-chip">영역 · ${esc(d.area ? d.area.name : '기본 영역')}</span>
          <span class="ob-chip indigo">중요도 · ${esc(OB_PRIORITY_LABELS[d.priority] || '보통')} (${esc(d.priority)})</span>
          ${d.milestone ? `<span class="ob-chip">마일스톤 · ${esc(truncText(d.milestone.title || d.milestone.milestone_id, 24))}</span>` : ''}`;
      }
      el.querySelectorAll('[data-ob-prio]').forEach(b => {
        b.setAttribute('aria-pressed', b.dataset.obPrio === d.priority ? 'true' : 'false');
      });
    }
    if (draftInp) {
      draftInp.addEventListener('input', () => {
        state.obDraftText = draftInp.value;
        if (draftCnt) draftCnt.textContent = `${draftInp.value.length} / 500`;
        refreshDraftChips();
        el.querySelectorAll('[data-ob-example]').forEach(b => {
          const ex = ONBOARDING_EXAMPLES.find(x => x.id === b.dataset.obExample);
          b.setAttribute('aria-pressed', ex && draftInp.value === ex.text ? 'true' : 'false');
        });
        if (draftMsg) { draftMsg.textContent = ''; draftMsg.className = 'ob-inline-msg'; }
      });
    }

    el.querySelectorAll('[data-ob-prio]').forEach(btn => btn.addEventListener('click', () => {
      const code = btn.dataset.obPrio;
      if (!Object.prototype.hasOwnProperty.call(OB_PRIORITY_LABELS, code)) return;
      state.obDraftPriority = code;
      refreshDraftChips();
    }));

    el.querySelectorAll('[data-ob-example]').forEach(btn => btn.addEventListener('click', () => {
      const ex = ONBOARDING_EXAMPLES.find(x => x.id === btn.dataset.obExample);
      if (!ex || !draftInp) return;
      draftInp.value = ex.text;
      draftInp.dispatchEvent(new Event('input', { bubbles: true }));
      draftInp.focus();
    }));

    let obDraftIdemKey = makeIdempotencyKey();
    let obDraftInFlight = false;
    el.querySelector('#btnObDraftSubmit')?.addEventListener('click', async () => {
      if (obDraftInFlight) return;
      const d = analyzeQuickDraft(draftInp ? draftInp.value : '');
      if (!d.text) {
        if (draftMsg) { draftMsg.textContent = '작업 내용을 한 줄 이상 입력해 주세요.'; draftMsg.className = 'ob-inline-msg err'; }
        draftInp?.focus();
        return;
      }
      if (!d.proj) {
        if (draftMsg) { draftMsg.textContent = '먼저 1단계에서 프로젝트를 등록해 주세요.'; draftMsg.className = 'ob-inline-msg err'; }
        openProjectModal(null);
        return;
      }
      const btn = el.querySelector('#btnObDraftSubmit');
      await runWithSubmitGuard(btn, async () => {
        try {
          const title = d.text.split(/\r?\n/)[0].slice(0, 120);
          const now = Date.now();
          await api('/api/tasks', {
            method: 'POST',
            headers: idempotencyHeaders(obDraftIdemKey),
            body: JSON.stringify({
              project_id: d.proj.project_id,
              area_id: d.area ? d.area.area_id : '',
              milestone_id: d.milestone ? d.milestone.milestone_id : null,
              title,
              priority: d.priority,
              start_at: now,
              due_at: now + 3 * 86400000,
            }),
          });
          obDraftIdemKey = makeIdempotencyKey();
          state.obDraftText = '';
          state.obDraftPriority = 'P1';
          toast(`과제가 등록되었습니다 (${OB_PRIORITY_LABELS[d.priority] || d.priority} · ${d.area ? d.area.name : '기본'})`, 'ok');
          await refreshAll();
          renderOnboardingHome(el);
        } catch (err) {
          if (draftMsg) { draftMsg.textContent = `등록 실패: ${err.message}`; draftMsg.className = 'ob-inline-msg err'; }
        }
      }, {
        busyLabel: '저장하는 중…',
        isLocked: () => obDraftInFlight,
        setLocked: v => { obDraftInFlight = v; },
      });
    });
  }

  // =========================================================
  // 뷰 0: 포트폴리오 헬스 타일 매트릭스 (UIX-R03: 10종 임원 요약 & 매트릭스 강화)
  // =========================================================
  function loadPfPrefs() {
    try {
      const v = localStorage.getItem('pt.pf.view');
      return {
        view: (v === 'table' || v === 'workspaces') ? v : 'grid', // BB-11: 카드 / 표 / 워크스페이스(기본 카드 유지)
        sort: localStorage.getItem('pt.pf.sort') || 'risk',
        filter: state.pfFilter || 'all',
        pinned: new Set(JSON.parse(localStorage.getItem('pt.proj.pinned') || '[]')),
      };
    } catch {
      return { view: 'grid', sort: 'risk', filter: state.pfFilter || 'all', pinned: new Set() };
    }
  }
  function toggleProjectPin(projectId) {
    const prefs = loadPfPrefs();
    if (prefs.pinned.has(projectId)) prefs.pinned.delete(projectId);
    else prefs.pinned.add(projectId);
    try { localStorage.setItem('pt.proj.pinned', JSON.stringify(Array.from(prefs.pinned))); } catch {}
    renderSidebarTree();
    renderMainView();
  }
  function isSafeGithubSlug(repo) {
    return /^[A-Za-z0-9_.-]+\/[A-Za-z0-9_.-]+$/.test(String(repo || '').trim());
  }

  // =========================================================
  // BB-11: Conductor-Style 통합 워크스페이스 매트릭스 & 실패 턴 1클릭 복구
  // (기존 /api/tasks/{id}/transition · /api/tasks/{id}/assign(dispatch_broker) ·
  //  /api/threads/{id}/comments 라우트만 재사용 — 신규 API 없음)
  // =========================================================
  const WS_ACTIVE_TASK_STATUSES = new Set(['running', 'dispatched', 'accepted', 'verifying']);
  const WS_RETRYABLE_TASK_STATUSES = new Set(['blocked', 'failed', 'rejected']);

  function wsTaskStatus(t) {
    return String((t && t.status) || '').toLowerCase();
  }

  function wsInflightItemsForArea(area) {
    const out = [];
    ((state.inflight || {}).sections || []).forEach(sec => {
      (sec.items || []).forEach(it => {
        if (!it) return;
        if ((it.area_id && it.area_id === area.area_id) || (it.area_name && it.area_name === area.name)) out.push(it);
      });
    });
    return out;
  }

  function wsPrItemForArea(items) {
    const withPr = items.filter(it => it && it.pr_number);
    if (withPr.length) return withPr[0];
    return items.find(it => it && it.section !== 'shipped' && it.section !== 'landed') || null;
  }

  function wsCiInfo(area, items, prItem) {
    const raw = String(((prItem && prItem.ci_status) || (area && area.ci_status) || '')).toLowerCase();
    const needYou = items.some(it => it && it.need_you);
    if (raw === 'failing' || raw === 'failed' || raw === 'error') return { key: 'fail', label: 'CI 실패' };
    if (needYou) return { key: 'await', label: '결단 대기' };
    if (raw === 'pending') return { key: 'run', label: 'CI 실행중' };
    if (raw === 'passing' || raw === 'passed' || raw === 'success') return { key: 'pass', label: 'CI 통과' };
    return { key: 'none', label: 'CI 기록 없음' };
  }

  function wsGlyphInfo(area, areaTasks, items, ciInfo) {
    const statuses = areaTasks.map(wsTaskStatus);
    if (ciInfo.key === 'fail' || statuses.some(s => s === 'failed' || s === 'rejected')) {
      return { key: 'fail', label: 'CI 실패 · 과제 실패' };
    }
    const hasBlocked = statuses.some(s => s === 'blocked');
    const hasReview = items.some(it => it && (it.section === 'ready_review' || it.section === 'to_approve'));
    const awaitingHuman = Boolean(area && !area.approved_by) || items.some(it => it && it.need_you);
    if (hasBlocked || hasReview || awaitingHuman) return { key: 'warn', label: '차단 · 검토 대기' };
    if (statuses.some(s => WS_ACTIVE_TASK_STATUSES.has(s))) return { key: 'run', label: '에이전트 작업 중' };
    return { key: 'idle', label: '유휴' };
  }

  function wsResolveDiff(area, areaTasks, prItem) {
    // 1) 인플라이트 PR 라인 카운터 (pr.additions/deletions — 제공 시)
    if (prItem && Number.isFinite(Number(prItem.additions)) && Number.isFinite(Number(prItem.deletions))) {
      return { add: Number(prItem.additions) || 0, del: Number(prItem.deletions) || 0, known: true };
    }
    // 2) 영역 diff 카운터 (area.diff_added/diff_removed — 제공 시)
    if (area && (Number.isFinite(Number(area.diff_added)) || Number.isFinite(Number(area.diff_removed)))) {
      return { add: Number(area.diff_added) || 0, del: Number(area.diff_removed) || 0, known: true };
    }
    // 3) 연결 과제 증거 diff 요약 (task.diff_added/diff_removed — 제공 시)
    const t = (areaTasks || []).find(x => Number.isFinite(Number(x.diff_added)) || Number.isFinite(Number(x.diff_removed)));
    if (t) return { add: Number(t.diff_added) || 0, del: Number(t.diff_removed) || 0, known: true };
    return { add: 0, del: 0, known: false };
  }

  function wsAreaAssignee(area, areaTasks) {
    const act = (areaTasks || []).find(t => t.assignee_id && WS_ACTIVE_TASK_STATUSES.has(wsTaskStatus(t)));
    if (act) return act.assignee_id;
    const any = (areaTasks || []).find(t => t.assignee_id);
    if (any) return any.assignee_id;
    return areaAgents(area)[0] || '';
  }

  function wsAreaRetryTask(area, areaTasks, items, ciInfo) {
    const blocked = (areaTasks || []).find(t => WS_RETRYABLE_TASK_STATUSES.has(wsTaskStatus(t)));
    if (blocked) return blocked;
    if (ciInfo.key === 'fail') {
      const prItem = wsPrItemForArea(items);
      if (prItem && prItem.id) {
        const linked = (state.tasks || []).find(x => x.task_id === prItem.id);
        if (linked) return linked;
      }
      const prNum = (prItem && prItem.pr_number) || (area && area.open_pr_number);
      if (prNum) return (areaTasks || []).find(t => t.pr_number === prNum) || null;
    }
    return null;
  }

  // teamd 상태머신 allowed_transitions와 1:1 대응하는 '이어하기' 목표 상태 산출
  function taskContinueTarget(status) {
    const s = String(status || '').toLowerCase();
    const ALLOWED = {
      queued: ['dispatched', 'blocked', 'cancelled', 'human_closed'],
      dispatched: ['accepted', 'running', 'requeued', 'blocked', 'cancelled', 'human_closed'],
      accepted: ['running', 'requeued', 'blocked', 'cancelled', 'human_closed'],
      running: ['verifying', 'requeued', 'blocked', 'cancelled', 'human_closed'],
      verifying: ['verified', 'running', 'requeued', 'blocked', 'cancelled', 'human_closed'],
      verified: ['done', 'requeued', 'blocked', 'cancelled', 'human_closed'],
      requeued: ['queued', 'blocked', 'cancelled', 'human_closed'],
      blocked: ['queued', 'requeued', 'cancelled', 'human_closed'],
    };
    const opts = ALLOWED[s] || [];
    if (opts.includes('running')) return 'running';
    if (opts.includes('queued')) return 'queued';
    if (opts.includes('requeued')) return 'requeued';
    if (opts.includes('dispatched')) return 'dispatched';
    return null;
  }

  // 재전송: 담당 피어 재배정(브로커 재전달) → 연결 논의 채널 웨이크 코멘트 순서의 폴백
  async function recoverTaskResend(t, idemKey) {
    const key = idemKey || makeIdempotencyKey();
    const cur = (state.tasks || []).find(x => x.task_id === t.task_id) || t;
    const assignee = cur.assignee_id || t.assignee_id || '';
    const status = wsTaskStatus(cur);
    if (assignee && status === 'queued') {
      try {
        const res = await api(`/api/tasks/${encodeURIComponent(cur.task_id)}/assign`, {
          method: 'POST',
          headers: idempotencyHeaders(key),
          body: JSON.stringify({ assignee_id: assignee, dispatch_broker: true, actor: 'human' })
        });
        const dispatched = Boolean(res && (res.dispatch || res.broker_msg_id));
        toast(dispatched
          ? `${cur.task_id} 재전송 완료 — 브로커로 과제가 다시 전달되었습니다.`
          : `${cur.task_id} 담당 피어(${assignee}) 재배정 완료 (브로커 미연결 · 다음 하트비트에 전달)`, 'ok');
        await refreshAll();
        return;
      } catch { /* 배정 실패 시 웨이크 코멘트로 폴백 */ }
    }
    const thr = (state.threads || []).find(x => x.task_id === cur.task_id);
    if (thr) {
      try {
        await api(`/api/threads/${encodeURIComponent(thr.thread_id)}/comments`, {
          method: 'POST',
          headers: idempotencyHeaders(key),
          body: JSON.stringify({
            author: 'human',
            body: `@${assignee || 'agent'} [재전송] 과제 ${cur.task_id} "${cur.title}" — 중단된 지점부터 이어서 진행해 주세요.`,
            mentions: assignee ? [assignee] : [],
            notify_last_agent: true
          })
        });
        toast(`${cur.task_id} 재전송 지시를 ${thr.thread_id} 채널로 전송했습니다 (마지막 응답 에이전트 깨우기).`, 'ok');
        await refreshAll();
        return;
      } catch (err) {
        toast(`재전송 실패: ${err.message}`, 'err');
        throw err;
      }
    }
    const msg = `재전송 경로 없음 — 담당 피어 배정 또는 연결된 논의 채널이 필요합니다 (${cur.task_id}).`;
    toast(msg, 'err');
    throw new Error(msg);
  }

  // 이어하기: 허용 전이에 맞춰 상태 복구(체크포인트) 후 담당 피어 재전송
  async function recoverTaskContinue(t, idemKey) {
    const key = idemKey || makeIdempotencyKey();
    const target = taskContinueTarget(t && t.status);
    if (!target) {
      toast(`현재 상태(${t.status})에서는 전이 불가 — 재전송만 실행합니다.`, 'info');
      return recoverTaskResend(t, key);
    }
    try {
      const r = await api(`/api/tasks/${encodeURIComponent(t.task_id)}/transition`, {
        method: 'POST',
        headers: idempotencyHeaders(key),
        body: JSON.stringify({ status: target, actor: 'human' })
      });
      toast(`${fmtHumanId(t.task_id, 'task')} → ${target} 이어하기 전이 완료 (마지막 체크포인트부터)`, 'ok', undoToastAction(r?._undoEntryId));
    } catch (err) {
      toast(`이어하기 전이 실패: ${err.message}`, 'err');
      throw err;
    }
    await recoverTaskResend(t, `${key}-resend`);
  }

  async function wsRetryTask(taskId, idemKey) {
    const t = (state.tasks || []).find(x => x.task_id === taskId);
    if (!t) { toast(`과제 ${taskId}를 찾을 수 없습니다.`, 'err'); return; }
    try {
      if (WS_RETRYABLE_TASK_STATUSES.has(wsTaskStatus(t))) await recoverTaskContinue(t, idemKey);
      else await recoverTaskResend(t, idemKey);
    } catch { /* 각 복구 함수 내부에서 toast 처리 */ }
  }

  function renderWorkspaceMatrixHtml(projs) {
    const scopeProj = state.projectId ? state.projects.find(p => p.project_id === state.projectId) : null;
    const scopeNote = scopeProj ? `
      <div class="ws-scope-note" role="note">현재 <b>${esc(scopeProj.name)}</b> 프로젝트 범위로 영역·과제가 로드되어 있습니다. 전체 워크스페이스를 함께 보려면 상단 프로젝트 선택을 <b>전체</b>로 변경하세요.</div>` : '';
    const legend = `
      <div class="ws-legend" aria-hidden="true">
        <span class="lg"><i style="background:var(--emerald-dark)"></i>실행 중</span>
        <span class="lg"><i style="background:var(--amber)"></i>차단·검토</span>
        <span class="lg"><i style="background:var(--red)"></i>CI 실패</span>
        <span class="lg"><i style="background:var(--muted)"></i>유휴</span>
      </div>`;
    const members = allPeerMembers();
    const groups = projs.map(p => {
      const projAreas = (state.areas || []).filter(a => a.project_id === p.project_id);
      const projTasks = (state.tasks || []).filter(t => t.project_id === p.project_id);
      const peerIds = new Set();
      projTasks.forEach(t => { if (t.assignee_id) peerIds.add(t.assignee_id); });
      projAreas.forEach(a => areaAgents(a).forEach(pid => peerIds.add(pid)));
      const onlineCnt = [...peerIds].filter(pid => {
        const m = members.find(x => x.peer_id === pid);
        return m && resolveMemberHostPresence(m).presence === 'online';
      }).length;

      const rows = projAreas.map(a => {
        const areaTasks = projTasks.filter(t => t.area_id === a.area_id);
        const items = wsInflightItemsForArea(a);
        const prItem = wsPrItemForArea(items);
        const ci = wsCiInfo(a, items, prItem);
        const glyph = wsGlyphInfo(a, areaTasks, items, ci);
        const diff = wsResolveDiff(a, areaTasks, prItem);
        const prNum = (prItem && prItem.pr_number) || a.open_pr_number || null;
        const retryTask = wsAreaRetryTask(a, areaTasks, items, ci);
        const assigneePid = wsAreaAssignee(a, areaTasks);
        const assigneeMember = assigneePid ? members.find(x => x.peer_id === assigneePid) : null;
        return { a, areaTasks, items, prItem, ci, glyph, diff, prNum, retryTask, assigneePid, assigneeMember };
      });
      const activeWs = rows.filter(r => r.glyph.key !== 'idle').length;
      const retryableCnt = rows.filter(r => r.retryTask).length;

      const rowsHtml = rows.length ? rows.map(r => {
        const branch = r.a.branch || 'main';
        const glyphCls = r.glyph.key === 'run' ? 'run' : r.glyph.key === 'warn' ? 'warn' : r.glyph.key === 'fail' ? 'fail' : 'idle';
        const prHtml = r.prNum
          ? `<button type="button" class="ws-pr-pill" data-ws-pr="${esc(r.a.area_id)}" title="PR #${r.prNum} 인플라이트 상세 열기" aria-label="PR ${r.prNum} 인플라이트 상세 열기">⑂ #${r.prNum}</button>`
          : `<span class="ws-pr-none">PR 대기</span>`;
        const ciHtml = `<span class="ws-ci-badge ${r.ci.key === 'pass' ? 'ok' : r.ci.key === 'run' ? 'run' : r.ci.key === 'fail' ? 'fail' : r.ci.key === 'await' ? 'warn' : ''}" title="CI 상태: ${esc(r.ci.label)}">● ${esc(r.ci.label)}</span>`;
        const diffHtml = r.diff.known
          ? `<span class="ws-diff-add" title="추가 라인">+${r.diff.add}</span><span class="ws-diff-del" title="삭제 라인">-${r.diff.del}</span>`
          : `<span class="ws-diff-wait" title="PR/증거 diff 집계가 아직 제공되지 않음">diff 대기</span>`;
        const peerHtml = r.assigneePid
          ? `<span class="ws-peer-pill" title="담당: ${esc(r.assigneePid)}${r.assigneeMember ? ` · ${esc(r.assigneeMember.host_name || '')}` : ''}">${agentAvatarHtml(r.assigneePid, 15, false, r.assigneeMember ? resolveMemberHostPresence(r.assigneeMember).presence === 'online' : false)}<span class="pp-id">${esc(r.assigneePid)}</span>${r.assigneeMember && r.assigneeMember.host_name ? `<span class="pp-host">· ${esc(r.assigneeMember.host_name)}</span>` : ''}</span>`
          : `<span class="ws-peer-pill" title="아직 담당 에이전트가 없습니다"><span class="pp-id">미배정</span></span>`;
        const retryHtml = r.retryTask
          ? `<button type="button" class="btn xs trb-resend" data-ws-retry="${esc(r.retryTask.task_id)}" title="중단 과제 ${esc(r.retryTask.task_id)} 체크포인트부터 이어하기 / 담당 에이전트 재전송" aria-label="워크스페이스 중단 과제 이어하기 또는 재전송">재전송/이어하기</button>`
          : '';
        return `
          <div class="ws-row ${r.glyph.key === 'fail' ? 'ws-row-fail' : ''}" data-ws-area="${esc(r.a.area_id)}">
            <div class="ws-glyph-col"><span class="ws-glyph ${glyphCls}" role="img" aria-label="${esc(r.glyph.label)}" title="${esc(r.glyph.label)}"></span></div>
            <div class="ws-id-col">
              <div class="ws-area-name" title="${esc(p.name)} › ${esc(r.a.name)} (${esc(branch)})">${esc(r.a.name)} <span class="ws-area-title-suffix">· ${esc(p.name)}</span></div>
              <div class="ws-id-pills">
                <span class="ws-branch-pill" title="브랜치: ${esc(branch)}"><span class="bp-ico" aria-hidden="true">⑂</span><span>${esc(branch)}</span></span>
                ${peerHtml}
              </div>
            </div>
            <div class="ws-pr-col">${prHtml}${ciHtml}</div>
            <div class="ws-diff">${diffHtml}</div>
            <div class="ws-acts">
              <button type="button" class="btn xs" data-ws-open-area="${esc(r.a.area_id)}" title="${esc(r.a.name)} 영역 인스펙터 열기" aria-label="${esc(r.a.name)} 영역 열기">열기</button>
              ${retryHtml}
            </div>
          </div>`;
      }).join('') : `
          <div class="ws-row-empty">아직 이 프로젝트에 로드된 영역(워크스페이스)이 없습니다 — 영역을 추가하거나 GitHub 동기화를 실행하세요.</div>`;

      return `
        <div class="ws-proj-grp" data-ws-proj="${esc(p.project_id)}">
          <div class="ws-proj-hdr">
            <span class="ws-proj-dot" style="background:${peerColor(p.project_id).bg}" aria-hidden="true"></span>
            <b class="ws-proj-name" title="${esc(p.name)}">${esc(p.name)}</b>
            <span class="ws-proj-repo" title="${esc(p.repo)}">${esc(p.repo)}</span>
            <span class="ws-meta-pill ${onlineCnt > 0 ? 'ok' : ''}">${onlineCnt > 0 ? '●' : '○'} 피어 ${onlineCnt}/${peerIds.size} 온라인</span>
            <span class="ws-meta-pill ${activeWs > 0 ? 'warn' : ''}">활성 WS ${activeWs}/${rows.length}</span>
            ${retryableCnt > 0 ? `<span class="ws-meta-pill warn">↻ 복구 필요 ${retryableCnt}</span>` : ''}
            <div class="ws-proj-acts">
              <button type="button" class="btn xs primary" data-open-ws="${esc(p.project_id)}" title="${esc(p.name)} 작업 현황 보기" aria-label="${esc(p.name)} 프로젝트 작업 현황 보기">진입</button>
            </div>
          </div>
          <div class="ws-rows">${rowsHtml}</div>
        </div>`;
    }).join('');

    return `<div class="ws-matrix" role="region" aria-label="프로젝트별 워크스페이스 매트릭스">${scopeNote}${legend}${groups}</div>`;
  }

  function hmMergeMilestones(overviewMs, fetchedMs, wbsMs) {
    const byId = new Map();
    const put = list => {
      if (!Array.isArray(list)) return;
      list.forEach(m => {
        if (!m || !m.milestone_id) return;
        const prev = byId.get(m.milestone_id) || {};
        byId.set(m.milestone_id, {
          ...prev,
          ...m,
          bottlenecks: Array.isArray(m.bottlenecks) ? m.bottlenecks : prev.bottlenecks,
          verified_count: m.verified_count !== undefined && m.verified_count !== null ? m.verified_count : prev.verified_count,
          start_at: m.start_at !== undefined && m.start_at !== null ? m.start_at : prev.start_at,
          due_at: m.due_at !== undefined && m.due_at !== null ? m.due_at : prev.due_at,
          due_changes: Array.isArray(m.due_changes) ? m.due_changes : (Array.isArray(prev.due_changes) ? prev.due_changes : []),
          first_due_at: m.first_due_at !== undefined && m.first_due_at !== null ? m.first_due_at : (prev.first_due_at ?? null),
        });
      });
    };
    const hasAny = Array.isArray(overviewMs) || (Array.isArray(fetchedMs) && fetchedMs.length > 0) || Array.isArray(wbsMs);
    if (!hasAny) return null;
    put(overviewMs);
    put(wbsMs);
    put(fetchedMs);
    return Array.from(byId.values());
  }

  function buildCurrentHomeModel(nowMs, projectIdOverride = undefined) {
    const homeMilestones = hmMergeMilestones(
      state.overview?.milestones,
      state.milestones,
      state.wbs && state.wbs.milestones
    );
    const scopePid = projectIdOverride !== undefined ? String(projectIdOverride || '') : (state.projectId || '');
    return buildHomeModel({
      tasks: Array.isArray(state.tasks) ? state.tasks : null,
      milestones: homeMilestones,
      devices: Array.isArray(state.devices) ? state.devices : null,
      inbox: Array.isArray(state.inbox) ? state.inbox : null,
      threads: Array.isArray(state.threads) ? state.threads : [],
      flow: state.flow ?? state.overview?.flow ?? null,
      projects: Array.isArray(state.projects) ? state.projects : [],
      areas: Array.isArray(state.areas) ? state.areas : [],
      people: Array.isArray(state.people) ? state.people : [],
      projectId: scopePid,
      now: nowMs !== undefined ? nowMs : Date.now(),
      overview: projectIdOverride !== undefined ? null : (state.overview || null),
    });
  }

  // v0.2.8 item 3 & 14: 홈과 결정 화면("확인할 일")이 공유하는 단일 목록 렌더러 & 인라인 액션 바인더
  function renderUnifiedInboxListHtml(rows, opts = {}) {
    const list = Array.isArray(rows) ? rows : [];
    const listId = opts.id ? ` id="${esc(opts.id)}"` : '';
    const showMeta = Boolean(opts.showMeta);
    const resolveConflictTitle = cid => {
      const hit = (state.tasks || []).find(t => t && t.task_id === cid);
      return (hit && hit.title) ? hit.title : cid;
    };
    return `<div class="hm-inbox-list"${listId}>
      ${list.map((row, idx) => {
        const refKind = row.targetType === 'inflight' ? 'pr' : (row.targetType || 'task');
        const refId = String(row.targetId || '').trim();
        const inboxKindAttr = row.actions[0]?.inboxKind || (row.linkMeta ? 'link_unconfirmed' : (row.conflictMeta ? 'link_conflict' : ''));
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
              ? `<button type="button" class="hm-inbox-reason pt-ref-block" data-ref="${esc(`${refKind}:${refId}`)}">${esc(row.reason)}</button>`
              : `<div class="hm-inbox-reason" data-noref="no-target">${esc(row.reason)}</div>`);
        const areasList = Array.isArray(row.areas) ? row.areas.filter(Boolean) : [];
        const metaChips = [];
        if (showMeta) {
          if (areasList.length >= 2) metaChips.push(`<span class="badge" data-noref="impact-summary">영향: ${esc(areasList.join(', '))}</span>`);
          else if (areasList.length === 1) {
            const aName = areasList[0];
            const realArea = (aName === '공용' || aName === '공통') ? null : (state.areas || []).find(x => x && (x.area_id === aName || x.name === aName));
            if (realArea) metaChips.push(refHtml({ kind: 'area', id: realArea.area_id, label: aName, cls: 'badge' }));
            else metaChips.push(`<span class="badge" data-noref="${esc(aName)}">${esc(aName)}</span>`);
          }
          if (row.waitAgeLabel) metaChips.push(`<span class="muted tabular-nums" data-noref="wait-age" style="font-size:11px">${esc(row.waitAgeLabel)}</span>`);
        } else if (areasList.length >= 2) {
          metaChips.push(`<span class="badge" data-noref="impact-summary">영향: ${esc(areasList.join(', '))}</span>`);
        }
        const titleHtml = refId
          ? refHtml({ kind: refKind, id: refId, label: row.title, cls: 'hm-inbox-title pt-ref-title', title: `${row.title} 열기` })
          : `<div class="hm-inbox-title" title="${esc(row.title)}" data-noref="no-target">${esc(row.title)}</div>`;
        return `
        <div class="hm-inbox-item" data-hm-row="${idx}" data-hm-key="${esc(row.key)}" data-hm-target-id="${esc(refId)}" data-hm-target-type="${esc(row.targetType)}" data-hm-inbox-kind="${esc(inboxKindAttr)}">
          <div class="hm-inbox-row">
            <span class="hm-kind-pill tone-${esc(row.tone)}" data-noref="status-label">${esc(row.kindLabel)}</span>
            <div class="hm-inbox-copy">
              ${titleHtml}
              ${detailHtml}
              ${metaChips.length ? `<div class="hm-inbox-meta" style="display:flex;gap:6px;flex-wrap:wrap;align-items:center;margin-top:4px">${metaChips.join('')}</div>` : ''}
            </div>
            ${row.actions.length ? `<div class="hm-inbox-acts">
              ${row.actions.map(act => `<button type="button" class="btn sm ${act.primary ? 'primary' : ''}" data-hm-act="${esc(act.action)}" data-hm-target-type="${esc(act.targetType)}" data-hm-target-id="${esc(act.targetId)}" data-hm-evidence-id="${esc(act.evidenceId || '')}" data-hm-inbox-kind="${esc(act.inboxKind || '')}" data-hm-proj="${esc(row.projectId || '')}" aria-label="${esc(`${row.title} ${act.label}`)}">${esc(act.label)}</button>`).join('')}
            </div>` : ''}
          </div>
          <div class="hm-inline-slot" hidden></div>
          <div class="hm-row-err" role="alert" hidden></div>
        </div>`;
      }).join('')}
    </div>`;
  }

  function bindUnifiedInboxActions(rootEl, opts = {}) {
    if (!rootEl) return;
    const stayOnInbox = Boolean(opts.stayOnInbox);
    const inFlightBtns = new WeakSet();
    rootEl.querySelectorAll('[data-hm-act]').forEach(btn => btn.addEventListener('click', async ev => {
      ev.stopPropagation();
      if (inFlightBtns.has(btn) || btn.disabled) return;
      inFlightBtns.add(btn);
      const act = btn.dataset.hmAct;
      const targetType = btn.dataset.hmTargetType;
      const targetId = btn.dataset.hmTargetId;
      const evidenceId = btn.dataset.hmEvidenceId || '';
      const inboxKind = btn.dataset.hmInboxKind || '';
      const itemEl = btn.closest('.hm-inbox-item');
      const siblingBtns = itemEl ? Array.from(itemEl.querySelectorAll('[data-hm-act]')) : [btn];
      const errEl = itemEl ? itemEl.querySelector('.hm-row-err') : null;
      const setErr = msg => {
        if (errEl) {
          errEl.textContent = msg || '';
          errEl.hidden = !msg;
        }
      };
      setErr('');
      const origTxt = btn.textContent;
      const actIdemKey = btn.dataset.idemKey || (btn.dataset.idemKey = makeIdempotencyKey());
      siblingBtns.forEach(b => { b.disabled = true; });
      btn.setAttribute('aria-busy', 'true');
      try {
        const findTask = id => (state.tasks || []).find(t => t && t.task_id === id) || null;
        const findInflight = id => {
          const secs = (state.inflight && Array.isArray(state.inflight.sections)) ? state.inflight.sections : [];
          for (const sec of secs) {
            const hit = (sec.items || []).find(it => it && (String(it.id || '') === String(id) || String(it.task_id || '') === String(id)));
            if (hit) return hit;
          }
          return null;
        };
        const closeInlineSlot = slot => {
          if (!slot) return;
          slot.hidden = true;
          slot.innerHTML = '';
          if (slot.dataset) {
            delete slot.dataset.mode;
            delete slot.dataset.lastTouchedAt;
          }
        };
        const touchInlineSlot = slot => {
          if (!slot || slot.hidden || !slot.dataset) return;
          if (!String(slot.dataset.mode || '').trim()) return;
          slot.dataset.lastTouchedAt = String(Date.now());
        };
        const bindInlineSlotTouch = slot => {
          if (!slot || slot._hmTouchBound || typeof slot.addEventListener !== 'function') return;
          slot._hmTouchBound = true;
          for (const evt of ['input', 'keydown', 'pointerdown', 'click', 'focusin']) {
            slot.addEventListener(evt, () => touchInlineSlot(slot));
          }
        };
        const flushAfterInlineClose = () => {
          if (typeof flushPendingSseRefresh === 'function') flushPendingSseRefresh();
        };
        if (act === 'unblock') {
          if (!targetId) throw new Error('대상 할일 ID가 없습니다.');
          const slotEl = itemEl ? itemEl.querySelector('.hm-inline-slot') : null;
          if (!slotEl) throw new Error('입력 영역을 열지 못했어요.');
          const wasOpen = !slotEl.hidden && slotEl.dataset.mode === 'unblock';
          rootEl.querySelectorAll('.hm-inline-slot').forEach(closeInlineSlot);
          if (wasOpen) {
            flushAfterInlineClose();
            return;
          }
          slotEl.dataset.mode = 'unblock';
          slotEl.dataset.lastTouchedAt = String(Date.now());
          bindInlineSlotTouch(slotEl);
          slotEl.hidden = false;
          slotEl.innerHTML = `
            <div class="hm-inline-panel" role="form" aria-label="막힘 풀어 주기">
              <input type="text" class="hm-inline-inp" placeholder="풀어 주는 이유나 답글 (선택)" maxlength="300" aria-label="풀어 주는 이유나 답글">
              <div class="hm-inline-acts">
                <button type="button" class="btn sm primary" data-hm-unblock-confirm="1">확인</button>
                <button type="button" class="btn sm ghost" data-hm-inline-cancel="1">취소</button>
              </div>
            </div>`;
          const inp = slotEl.querySelector('.hm-inline-inp');
          const confirmBtn = slotEl.querySelector('[data-hm-unblock-confirm]');
          const cancelBtn = slotEl.querySelector('[data-hm-inline-cancel]');
          const unblockIdemKey = makeIdempotencyKey();
          let unblockInFlight = false;
          const doUnblock = async () => {
            if (unblockInFlight) return;
            setErr('');
            const note = String((inp && inp.value) || '').trim();
            await runWithSubmitGuard(confirmBtn, async () => {
              try {
                if (note) {
                  await api(`/api/tasks/${encodeURIComponent(targetId)}/comments`, {
                    method: 'POST',
                    headers: idempotencyHeaders(`${unblockIdemKey}-cmt`),
                    body: JSON.stringify({ author: 'human', body: note, entry_kind: 'comment' }),
                  });
                }
                const tk = findTask(targetId);
                const nextSt = (tk && taskContinueTarget(tk.status)) || 'queued';
                const r = await api(`/api/tasks/${encodeURIComponent(targetId)}/transition`, {
                  method: 'POST',
                  headers: idempotencyHeaders(unblockIdemKey),
                  body: JSON.stringify({ status: nextSt, actor: 'human' }),
                });
                toast(`${(tk && tk.title) || '할일'} 막힘을 풀었어요.`, 'ok', undoToastAction(r?._undoEntryId));
                closeInlineSlot(slotEl);
                const hadPending = Boolean(state.pendingSseRefresh);
                flushAfterInlineClose();
                if (!hadPending || state.pendingSseRefresh) {
                  state.pendingSseRefresh = false;
                  await refreshAll();
                }
              } catch (e2) {
                setErr((e2 && e2.message) ? e2.message : '막힘 해제에 실패했어요.');
              }
            }, {
              busyLabel: '처리하는 중…',
              isLocked: () => unblockInFlight,
              setLocked: v => { unblockInFlight = v; },
            });
          };
          confirmBtn?.addEventListener('click', doUnblock);
          cancelBtn?.addEventListener('click', () => { closeInlineSlot(slotEl); flushAfterInlineClose(); });
          inp?.addEventListener('keydown', e2 => {
            const ime = (typeof isImeComposing === "function") ? isImeComposing(e2) : Boolean(e2 && (e2.isComposing || e2.keyCode === 229 || e2.which === 229));
            if (ime) return;
            if (e2.key === 'Enter') { e2.preventDefault(); doUnblock(); }
            else if (e2.key === 'Escape') { closeInlineSlot(slotEl); flushAfterInlineClose(); }
          });
          inp?.focus();
          return;
        } else if (act === 'close') {
          if (!targetId) throw new Error('대상 할일 ID가 없습니다.');
          const tk = findTask(targetId);
          const st = String((tk && tk.status) || '').trim().toLowerCase();
          const tkHasPr = Boolean(tk && tk.pr_number !== null && tk.pr_number !== undefined && tk.pr_number !== '' && typeof tk.pr_number !== 'boolean' && Number.isFinite(Number(tk.pr_number)) && Number(tk.pr_number) > 0);
          if (!tk || tkHasPr || inboxKind === 'member_check' || st !== 'verified') {
            if (tkHasPr) {
              const inf = findInflight(targetId);
              if (inf) { await openInflightInspector(inf); return; }
            }
            if (tk) { await openRef({ kind: 'task', id: tk.task_id }); return; }
            await openList({ kind: 'task', filter: state.projectId ? { project: state.projectId } : {} });
            return;
          }
          const r = await api(`/api/tasks/${encodeURIComponent(targetId)}/transition`, {
            method: 'POST',
            headers: idempotencyHeaders(actIdemKey),
            body: JSON.stringify({ status: 'done', actor: 'human' }),
          });
          delete btn.dataset.idemKey;
          toast(`${tk.title || '할일'} 마감 처리했어요.`, 'ok', undoToastAction(r?._undoEntryId));
          await refreshAll();
        } else if (act === 'inspect') {
          if (targetType === 'inflight' || inboxKind === 'merge_pr') {
            const inf = findInflight(targetId);
            if (inf) { await openRef({ kind: 'pr', id: inf.id || inf.pr_number }); return; }
          }
          const tk = findTask(targetId);
          if (tk) { await openRef({ kind: 'task', id: tk.task_id }); return; }
          await openList({ kind: 'task', filter: state.projectId ? { project: state.projectId } : {} });
        } else if (act === 'reassign') {
          const tk = findTask(targetId);
          if (!tk) throw new Error('해당 할일을 찾을 수 없습니다.');
          const slotEl = itemEl ? itemEl.querySelector('.hm-inline-slot') : null;
          if (!slotEl) throw new Error('확인 영역을 열지 못했어요.');
          const wasOpen = !slotEl.hidden && slotEl.dataset.mode === 'reassign';
          rootEl.querySelectorAll('.hm-inline-slot').forEach(closeInlineSlot);
          if (wasOpen) {
            flushAfterInlineClose();
            return;
          }
          const ownerLbl = (typeof hmAssigneeLabel === 'function')
            ? hmAssigneeLabel(tk)
            : (tk.assignee_person || tk.assignee_host || tk.assignee_id || '현재 담당');
          slotEl.dataset.mode = 'reassign';
          slotEl.dataset.lastTouchedAt = String(Date.now());
          bindInlineSlotTouch(slotEl);
          slotEl.hidden = false;
          slotEl.innerHTML = `
            <div class="hm-inline-panel" role="region" aria-label="다시 맡기기 확인">
              <p class="hm-inline-msg">${esc(ownerLbl)}에서 떼어 다른 쪽이 맡게 할까요?</p>
              <div class="hm-inline-acts">
                <button type="button" class="btn sm primary" data-hm-reassign-confirm="1">떼고 다시 맡기기</button>
                <button type="button" class="btn sm ghost" data-hm-inline-cancel="1">취소</button>
              </div>
            </div>`;
          const confirmBtn = slotEl.querySelector('[data-hm-reassign-confirm]');
          const cancelBtn = slotEl.querySelector('[data-hm-inline-cancel]');
          const reassignIdemKey = makeIdempotencyKey();
          let reassignInFlight = false;
          confirmBtn?.addEventListener('click', async () => {
            if (reassignInFlight) return;
            setErr('');
            await runWithSubmitGuard(confirmBtn, async () => {
              try {
                const curSt = String(tk.status || '').trim().toLowerCase();
                const canRequeue = ['dispatched', 'accepted', 'running', 'verifying', 'verified', 'blocked'].includes(curSt);
                if (canRequeue) {
                  await api(`/api/tasks/${encodeURIComponent(tk.task_id)}/transition`, {
                    method: 'POST',
                    headers: idempotencyHeaders(`${reassignIdemKey}-tr`),
                    body: JSON.stringify({ status: 'requeued', actor: 'human' }),
                  });
                }
                await api(`/api/tasks/${encodeURIComponent(tk.task_id)}`, {
                  method: 'PATCH',
                  headers: idempotencyHeaders(reassignIdemKey),
                  body: JSON.stringify({ assignee_id: null, actor: 'human' }),
                });
                tk.status = canRequeue ? 'requeued' : tk.status;
                tk.assignee_id = null;
                tk.assignee_person_id = null;
                toast(`${tk.title || '할일'} 담당을 떼어 다시 맡길 수 있게 했어요.`, 'ok');
                closeInlineSlot(slotEl);
                const hadPending = Boolean(state.pendingSseRefresh);
                flushAfterInlineClose();
                if (!hadPending || state.pendingSseRefresh) {
                  state.pendingSseRefresh = false;
                  await refreshAll();
                }
              } catch (e2) {
                setErr((e2 && e2.message) ? e2.message : '다시 맡기기 처리에 실패했어요.');
              }
            }, {
              busyLabel: '처리하는 중…',
              isLocked: () => reassignInFlight,
              setLocked: v => { reassignInFlight = v; },
            });
          });
          cancelBtn?.addEventListener('click', () => { closeInlineSlot(slotEl); flushAfterInlineClose(); });
          confirmBtn?.focus();
          return;
        } else if (act === 'decide') {
          if (!targetId) {
            await openList({ kind: 'decision', filter: { view: 'room' } });
            return;
          }
          if (stayOnInbox) {
            state.activeThreadId = targetId;
            await ensureThreadDetail(targetId, true);
            await openThreadInspector(targetId);
            return;
          }
          state.activeThreadId = targetId;
          await openRef({ kind: 'thread', id: targetId });
        } else if (act === 'approve') {
          if (!targetId) throw new Error('승인 대상 ID가 없습니다.');
          if (targetType === 'area' || inboxKind === 'area_approval') {
            await api(`/api/areas/${encodeURIComponent(targetId)}/approve`, {
              method: 'POST',
              headers: idempotencyHeaders(actIdemKey),
              body: JSON.stringify({ approved_by: 'human' }),
            });
            toast('영역 경계를 승인했어요.', 'ok');
          } else {
            await api(`/api/tasks/${encodeURIComponent(targetId)}/approve-proposal`, {
              method: 'POST',
              headers: idempotencyHeaders(actIdemKey),
              body: JSON.stringify({}),
            });
            const tk = findTask(targetId);
            toast(`${(tk && tk.title) || '제안된 할일'} 승인했어요.`, 'ok');
          }
          delete btn.dataset.idemKey;
          await refreshAll();
        } else if (act === 'confirm_link' || act === 'dismiss_link') {
          if (!targetId || !evidenceId) throw new Error('할일 ID 또는 증거 ID가 없습니다.');
          const isConfirm = act === 'confirm_link';
          const endpoint = isConfirm ? 'confirm-link' : 'dismiss-link';
          await api(`/api/tasks/${encodeURIComponent(targetId)}/evidence/${encodeURIComponent(evidenceId)}/${endpoint}`, {
            method: 'POST',
            headers: idempotencyHeaders(actIdemKey),
            body: JSON.stringify({}),
          });
          delete btn.dataset.idemKey;
          toast(isConfirm ? '이 할일의 통과로 연결을 확인했어요.' : '연결 후보를 제외했어요.', 'ok');
          await refreshAll();
        } else if (act === 'approve_member_done') {
          if (!targetId) throw new Error('대상 할일 정보를 찾을 수 없어요.');
          await api(`/api/tasks/${encodeURIComponent(targetId)}/member-check/approve`, {
            method: 'POST',
            headers: idempotencyHeaders(actIdemKey),
            body: JSON.stringify({}),
          });
          delete btn.dataset.idemKey;
          const tk = findTask(targetId);
          toast(`${(tk && tk.title) || '할일'} 확인했어요.`, 'ok');
          await refreshAll();
        } else if (act === 'return_member_done') {
          if (!targetId) throw new Error('대상 할일 정보를 찾을 수 없어요.');
          const slotEl = itemEl ? itemEl.querySelector('.hm-inline-slot') : null;
          if (!slotEl) throw new Error('입력 영역을 열지 못했어요.');
          const wasOpen = !slotEl.hidden && slotEl.dataset.mode === 'return_member_done';
          rootEl.querySelectorAll('.hm-inline-slot').forEach(closeInlineSlot);
          if (wasOpen) {
            flushAfterInlineClose();
            return;
          }
          if (errEl && !errEl.id) {
            errEl.id = `hm-ret-err-${Math.random().toString(36).slice(2, 9)}`;
          }
          const descAttr = (errEl && errEl.id) ? ` aria-describedby="${esc(errEl.id)}"` : '';
          slotEl.dataset.mode = 'return_member_done';
          slotEl.dataset.lastTouchedAt = String(Date.now());
          bindInlineSlotTouch(slotEl);
          slotEl.hidden = false;
          slotEl.innerHTML = `
            <div class="hm-inline-panel" role="form" aria-label="고칠 점 남기고 돌려보내기">
              <input type="text" class="hm-inline-inp" placeholder="고칠 점을 한 줄 적어 주세요" maxlength="500" aria-label="고칠 점"${descAttr} required>
              <div class="hm-inline-acts">
                <button type="button" class="btn sm primary" data-hm-return-confirm="1">돌려보내기</button>
                <button type="button" class="btn sm ghost" data-hm-inline-cancel="1">취소</button>
              </div>
            </div>`;
          const inp = slotEl.querySelector('.hm-inline-inp');
          const confirmBtn = slotEl.querySelector('[data-hm-return-confirm]');
          const cancelBtn = slotEl.querySelector('[data-hm-inline-cancel]');
          const returnIdemKey = makeIdempotencyKey();
          let returnInFlight = false;
          inp?.addEventListener('input', () => {
            inp.removeAttribute('aria-invalid');
            if (errEl && errEl.textContent === '고칠 점을 한 줄 적어 주세요.') setErr('');
          });
          const doReturn = async () => {
            if (returnInFlight) return;
            const note = String((inp && inp.value) || '').trim();
            if (!note) {
              inp?.setAttribute('aria-invalid', 'true');
              setErr('고칠 점을 한 줄 적어 주세요.');
              inp?.focus();
              return;
            }
            setErr('');
            inp?.removeAttribute('aria-invalid');
            await runWithSubmitGuard(confirmBtn, async () => {
              try {
                await api(`/api/tasks/${encodeURIComponent(targetId)}/member-check/return`, {
                  method: 'POST',
                  headers: idempotencyHeaders(returnIdemKey),
                  body: JSON.stringify({ note }),
                });
                const tk = findTask(targetId);
                toast(`${(tk && tk.title) || '할일'} 돌려보냈어요.`, 'ok');
                closeInlineSlot(slotEl);
                const hadPending = Boolean(state.pendingSseRefresh);
                flushAfterInlineClose();
                if (!hadPending || state.pendingSseRefresh) {
                  state.pendingSseRefresh = false;
                  await refreshAll();
                }
              } catch (e2) {
                setErr((e2 && e2.message) ? e2.message : '돌려보내기에 실패했어요.');
              }
            }, {
              busyLabel: '보내는 중…',
              isLocked: () => returnInFlight,
              setLocked: v => { returnInFlight = v; },
            });
          };
          confirmBtn?.addEventListener('click', doReturn);
          cancelBtn?.addEventListener('click', () => {
            setErr('');
            closeInlineSlot(slotEl);
            flushAfterInlineClose();
          });
          inp?.addEventListener('keydown', e2 => {
            const ime = (typeof isImeComposing === 'function') ? isImeComposing(e2) : Boolean(e2 && (e2.isComposing || e2.keyCode === 229 || e2.which === 229));
            if (ime) return;
            if (e2.key === 'Enter') { e2.preventDefault(); doReturn(); }
            else if (e2.key === 'Escape') {
              setErr('');
              closeInlineSlot(slotEl);
              flushAfterInlineClose();
            }
          });
          inp?.focus();
          return;
        } else if (act === 'ask') {
          if (!targetId) throw new Error('대상 할일 정보를 찾을 수 없어요.');
          await openRef({ kind: 'task', id: targetId });
          requestAnimationFrame(() => {
            const wlForm = document.querySelector('#taskWorklogForm');
            const cmtBtn = wlForm?.querySelector('[data-wl-kind="comment"]');
            if (cmtBtn) cmtBtn.click();
            const bodyInp = wlForm?.querySelector('textarea[name="body"]');
            if (bodyInp) {
              bodyInp.scrollIntoView?.({ block: 'nearest' });
              bodyInp.focus();
            }
          });
          return;
        } else if (act === 'view_task') {
          if (targetId) await openRef({ kind: 'task', id: targetId });
          else await openList({ kind: 'task', filter: state.projectId ? { project: state.projectId } : {} });
        }
      } catch (err) {
        const msg = (err && err.message) ? err.message : '처리에 실패했어요. 잠시 후 다시 시도해 주세요.';
        setErr(msg);
        toast(msg, 'err');
      } finally {
        inFlightBtns.delete(btn);
        btn.removeAttribute('aria-busy');
        siblingBtns.forEach(b => { b.disabled = false; });
        btn.textContent = origTxt;
      }
    }));
  }

  const HOME_LAST_SEEN_KEY = 'pt.home.lastSeenAt';
  const HOME_CATCHUP_THRESHOLD_MS = 4 * 60 * 60 * 1000;

  function hmParseAnyTsMs(val) {
    if (val === null || val === undefined || val === '') return null;
    if (typeof val === 'number' && Number.isFinite(val)) {
      if (val <= 0) return null;
      return val < 1e12 ? val * 1000 : val;
    }
    if (typeof val === 'string') {
      const s = val.trim();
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

  function hmCleanParticipantName(raw, fallback = '에이전트') {
    const s = String(raw || '').trim();
    if (!s || /^(?:mcp-|dev-|per-|tsk-|prj-|ms-|ar-|thr-)/i.test(s)) return fallback;
    return s;
  }

  function computeHomeCatchup(homeModel, nowMs) {
    let rawLastSeen = '';
    try { rawLastSeen = localStorage.getItem(HOME_LAST_SEEN_KEY) || ''; } catch { return null; }
    const lastSeenAt = hmParseAnyTsMs(rawLastSeen);
    if (!lastSeenAt) {
      try { localStorage.setItem(HOME_LAST_SEEN_KEY, String(nowMs)); } catch {}
      return null;
    }
    if (nowMs - lastSeenAt <= HOME_CATCHUP_THRESHOLD_MS) return null;

    const scopePid = String(state.projectId || '').trim();
    const scopedTasks = (state.tasks || []).filter(t => t && (!scopePid || !t.project_id || t.project_id === scopePid));
    const doneIds = [];
    const blockedIds = [];

    scopedTasks.forEach(t => {
      const tid = String(t.task_id || '').trim();
      if (!tid) return;
      const st = String(t.status || '').trim().toLowerCase();
      if (st === 'done' || st === 'human_closed') {
        const ts = hmParseAnyTsMs(t.closed_at ?? t.done_at ?? t.completed_at ?? t.updated_at);
        if (ts !== null && ts > lastSeenAt) doneIds.push(tid);
      } else if (st === 'blocked' || st === 'failed') {
        const ts = hmParseAnyTsMs(t.blocked_at ?? t.updated_at);
        if (ts !== null && ts > lastSeenAt) blockedIds.push(tid);
      }
    });

    const decisionKeys = new Set();
    ((homeModel && Array.isArray(homeModel.inboxItems)) ? homeModel.inboxItems : []).forEach(it => {
      if (!it || it.category !== 'decision') return;
      const ts = hmParseAnyTsMs(it.createdAt ?? it.updatedAt);
      if (ts !== null && ts > lastSeenAt) {
        decisionKeys.add(String(it.key || it.targetId || decisionKeys.size));
      }
    });
    (state.threads || []).forEach(th => {
      if (!th || (scopePid && th.project_id && th.project_id !== scopePid)) return;
      const st = String(th.status || '').trim().toLowerCase();
      const needsHuman = Boolean(th.needs_human) || st === 'needs_reply';
      if (!needsHuman) return;
      const ts = hmParseAnyTsMs(th.updated_at ?? th.created_at);
      if (ts !== null && ts > lastSeenAt) {
        decisionKeys.add(th.thread_id ? `thread:${th.thread_id}` : `th:${decisionKeys.size}`);
      }
    });

    const doneCount = doneIds.length;
    const blockedCount = blockedIds.length;
    const decisionCount = decisionKeys.size;
    if (doneCount === 0 && blockedCount === 0 && decisionCount === 0) return null;
    return { lastSeenAt, doneIds, blockedIds, doneCount, blockedCount, decisionCount };
  }

  function computeIdleAndOverload() {
    const scopePid = String(state.projectId || '').trim();
    const CLOSED = new Set(['done', 'human_closed', 'cancelled']);
    const activeByAgent = new Map();
    (state.tasks || []).forEach(t => {
      if (!t || (scopePid && t.project_id && t.project_id !== scopePid)) return;
      if (typeof isHumanAssignedTask === 'function' && isHumanAssignedTask(t)) return;
      const st = String(t.status || '').trim().toLowerCase();
      if (CLOSED.has(st)) return;
      const aid = String(t.assignee_id || '').trim();
      if (!aid) return;
      activeByAgent.set(aid, (activeByAgent.get(aid) || 0) + 1);
    });

    const participantPeerIds = new Set(
      (Array.isArray(state.projectParticipants) ? state.projectParticipants : [])
        .map(p => String((p && p.peer_id) || '').trim())
        .filter(Boolean)
    );
    const liveDevs = (state.devices || []).filter(d => d && !isDeviceRevoked(d));
    const idleAgents = [];
    const idleDevices = [];
    const loadCandidates = [];
    const seenAgentIds = new Set();

    liveDevs.forEach(d => {
      const online = isDeviceOnline(d);
      const hostName = hmCleanParticipantName(d.display_name, '컴퓨터');
      const members = Array.isArray(d.members) ? d.members.filter(Boolean) : [];
      const inProjDev = !scopePid || d.in_project === true || members.some(m => participantPeerIds.has(String(m.peer_id || '').trim()));

      members.forEach(m => {
        const peerId = String(m.peer_id || '').trim();
        if (!peerId || seenAgentIds.has(peerId)) return;
        seenAgentIds.add(peerId);
        const roleLabel = typeof humanRoleLabel === 'function' ? humanRoleLabel(m.role || 'coder') : '에이전트';
        const cleanName = hmCleanParticipantName(m.display_name, roleLabel || hostName);
        const cnt = Math.max(activeByAgent.get(peerId) || 0, Number(m.active_tasks || 0));
        loadCandidates.push({ peerId, name: cleanName, hostId: d.host_id || '', count: cnt, online });
        if (online && cnt === 0) {
          idleAgents.push({
            kind: 'agent',
            peerId,
            hostId: d.host_id || '',
            selectValue: `agent:${peerId}`,
            name: cleanName,
            hostName,
            inProj: inProjDev,
          });
        }
      });

      if (online && members.length === 0) {
        const devTasks = typeof getActiveDeviceTasks === 'function' ? getActiveDeviceTasks(d) : [];
        if (devTasks.length === 0) {
          idleDevices.push({
            kind: 'device',
            peerId: '',
            hostId: d.host_id || '',
            selectValue: '',
            name: hostName,
            hostName,
            inProj: inProjDev,
          });
        }
      }
    });

    activeByAgent.forEach((cnt, peerId) => {
      if (seenAgentIds.has(peerId)) return;
      loadCandidates.push({
        peerId,
        name: hmCleanParticipantName(typeof resolvePeerDisplayName === 'function' ? resolvePeerDisplayName(peerId) : peerId, '에이전트'),
        hostId: '',
        count: cnt,
        online: false,
      });
    });

    idleAgents.sort((a, b) => Number(b.inProj) - Number(a.inProj) || a.name.localeCompare(b.name, 'ko'));
    idleDevices.sort((a, b) => Number(b.inProj) - Number(a.inProj) || a.name.localeCompare(b.name, 'ko'));
    const idleTarget = idleAgents[0] || idleDevices[0] || null;

    const overloaded = loadCandidates
      .filter(c => c.count >= 4)
      .sort((a, b) => b.count - a.count || Number(b.online) - Number(a.online));
    const overloadAgent = overloaded[0] || null;

    return { idleTarget, overloadAgent };
  }

  function openQuickAssignModal(unassignedList, idleTarget) {
    const items = (Array.isArray(unassignedList) ? unassignedList : []).filter(t => t && t.taskId);
    if (!items.length) {
      toast('맡길 수 있는 할일이 없어요.', 'info');
      return;
    }
    const first = items[0];
    const matchedTask = (state.tasks || []).find(t => t && t.task_id === first.taskId);
    const pid = String((matchedTask && matchedTask.project_id) || state.projectId || '');
    const preselect = idleTarget && idleTarget.selectValue ? idleTarget.selectValue : '';
    const taskOptionsHtml = items.map(t => `<option value="${esc(t.taskId)}">${esc(truncText(t.title || '할일', 60))}</option>`).join('');
    const assigneeOptionsHtml = buildAssigneeSelectOptionsHtml(pid, preselect, { unassignedLabel: '담당 선택...' });

    openModal('손이 빈 쪽에 할일 맡기기', `
      <div class="pt-assign-run-box">
        <div class="f-group">
          <label for="hmQaTask">맡길 할일</label>
          <select id="hmQaTask" required>${taskOptionsHtml}</select>
        </div>
        <div class="f-group" style="margin-top:8px">
          <label for="hmQaAssignee">맡을 쪽</label>
          <select id="hmQaAssignee" required>${assigneeOptionsHtml}</select>
        </div>
        <div id="hmQaErr" class="pt-inline-err" role="alert" hidden></div>
      </div>
    `, async () => {
      const taskSel = document.getElementById('hmQaTask');
      const assignSel = document.getElementById('hmQaAssignee');
      const errEl = document.getElementById('hmQaErr');
      const tid = String((taskSel && taskSel.value) || '').trim();
      const rawAssignee = String((assignSel && assignSel.value) || '').trim();
      const parsed = parseAssigneeSelection(rawAssignee);
      if (!tid || !parsed.kind) {
        if (errEl) {
          errEl.textContent = !tid ? '맡길 할일을 골라 주세요.' : '맡을 쪽을 골라 주세요.';
          errEl.hidden = false;
        }
        (!tid ? taskSel : assignSel)?.focus();
        return false;
      }
      if (errEl) { errEl.textContent = ''; errEl.hidden = true; }
      const payload = { ...buildAssigneePatchPayload(rawAssignee), dispatch_broker: true, actor: 'human' };
      try {
        await api(`/api/tasks/${encodeURIComponent(tid)}/assign`, {
          method: 'POST',
          headers: idempotencyHeaders(currentModalIdempotencyKey()),
          body: JSON.stringify(payload),
        });
        const targetLabel = parsed.kind === 'human'
          ? hmCleanParticipantName(lookupPersonDisplayName(parsed.assignee_person_id), '팀원')
          : hmCleanParticipantName(resolvePeerDisplayName(parsed.assignee_id), (idleTarget && idleTarget.name) || '에이전트');
        toast(`${targetLabel} 쪽에 할일을 맡겼어요.`, 'ok');
        closeModal();
        await refreshAll();
      } catch (err) {
        if (errEl) {
          errEl.textContent = (err && err.message) ? err.message : '맡기기에 실패했어요.';
          errEl.hidden = false;
        }
        return false;
      }
    });
    const okBtn = document.getElementById('btnSubmitModal');
    if (okBtn) okBtn.textContent = '맡기기';
  }

  function renderPortfolioView(el) {
    if (state.overview && !state.initialDataLoaded) {
      markInitialDataLoaded();
    }
    if (!state.initialDataLoaded && !state.overview && !state.projects.length) {
      el.innerHTML = renderInitialSkeletonHtml({ label: '홈 화면 자료를 불러오는 중', cards: 4 });
      scheduleSkeletonSlowHint(el);
      return;
    }

    let obSkipped = false;
    let obBannerHidden = false;
    try {
      obSkipped = localStorage.getItem('pt.onboarding.skipped') === '1';
      obBannerHidden = localStorage.getItem('pt.onboarding.bannerHidden') === '1';
    } catch {}
    if (state.onboardingOpen || (state.projects.length === 0 && !obSkipped)) {
      renderOnboardingHome(el);
      return;
    }
    const obModel = computeOnboardingModel();
    const nextObStep = obModel.firstTodoIdx >= 0 ? obModel.steps[obModel.firstTodoIdx] : null;
    const obStripHtml = (nextObStep && !obBannerHidden) ? `
      <div class="ob-strip" role="region" aria-label="워크스페이스 초기 설정 진행">
        <div class="ob-strip-left">
          <span class="badge indigo tabular-nums">✦ 시작 ${obModel.doneCount}/${obModel.total}</span>
          <div class="ob-strip-bar" role="progressbar" aria-valuenow="${obModel.doneCount}" aria-valuemin="0" aria-valuemax="${obModel.total}" aria-label="시작 설정 진행률"><div class="ob-strip-fill" style="width:${obModel.pct}%"></div></div>
          <span class="ob-strip-next" style="font-size:12px"><b>다음 단계:</b> ${esc(nextObStep.title)}</span>
        </div>
        <div class="ob-strip-actions">
          <button type="button" class="btn xs primary" id="btnPfOpenObStrip">이어서 설정</button>
          <button type="button" class="btn xs ghost" id="btnPfHideObStrip" title="진행 배너 숨기기" aria-label="온보딩 진행 배너 숨기기">숨기기</button>
        </div>
      </div>` : '';

    const prefs = loadPfPrefs();
    state.pfExpandedTodos = state.pfExpandedTodos || new Set();
    const baseProjs = state.projects.filter(p => matchSearch(p.name, p.project_id, p.repo, p.description, p.deploy_env));
    const hasProjRisk = p => {
      const s = p.summary || {};
      return (s.task_blocked || 0) > 0 || (s.drift_count || 0) > 0 || (s.inbox_count || 0) > 0;
    };
    const isDoneProj = p => {
      const { done, total } = readHubProgress(p.summary, { doneKey: 'task_done', totalKey: 'task_total' });
      return p.status === 'archived' || (total > 0 && done >= total);
    };
    const cntAll = baseProjs.length;
    const cntRisk = baseProjs.filter(hasProjRisk).length;
    const cntActive = baseProjs.filter(p => p.status === 'active' && !isDoneProj(p)).length;
    const cntDone = baseProjs.filter(isDoneProj).length;

    let projs = baseProjs.filter(p => {
      if (prefs.filter === 'risk') return hasProjRisk(p);
      if (prefs.filter === 'active') return p.status === 'active' && !isDoneProj(p);
      if (prefs.filter === 'done') return isDoneProj(p);
      return true;
    });

    const riskScore = p => {
      const s = p.summary || {};
      return (s.task_blocked || 0) * 10 + (s.drift_count || 0) * 5 + (s.inbox_count || 0) * 3;
    };
    const openTodosOf = p => {
      const rt = p.summary?.repo_todos;
      return rt ? Math.max(0, (Number(rt.total) || 0) - (Number(rt.done) || 0)) : 0;
    };
    const liveRunOfSummary = s => {
      if (s && s.task_live_running !== undefined && s.task_live_running !== null && Number.isFinite(Number(s.task_live_running))) {
        return Math.max(0, Number(s.task_live_running));
      }
      return Number((s && s.task_running) || 0);
    };
    const liveRunOfProject = p => {
      const pid = p && p.project_id;
      const pTasks = pid ? (state.tasks || []).filter(t => t && t.project_id === pid) : [];
      if (pTasks.length > 0) {
        return pTasks.filter(t => typeof tasksIsDoing === 'function'
          ? tasksIsDoing(t)
          : (t.status === 'running' || t.status === 'dispatched' || t.status === 'accepted')).length;
      }
      return liveRunOfSummary(p && p.summary);
    };
    projs.sort((a, b) => {
      const pinDiff = Number(prefs.pinned.has(b.project_id)) - Number(prefs.pinned.has(a.project_id));
      if (pinDiff !== 0) return pinDiff;
      if (prefs.sort === 'pct') {
        return readHubProgress(b.summary, { doneKey: 'task_done', totalKey: 'task_total' }).pct
          - readHubProgress(a.summary, { doneKey: 'task_done', totalKey: 'task_total' }).pct;
      }
      if (prefs.sort === 'todos') return openTodosOf(b) - openTodosOf(a);
      if (prefs.sort === 'active') return liveRunOfSummary(b.summary) - liveRunOfSummary(a.summary);
      if (prefs.sort === 'name') return String(a.name || '').localeCompare(String(b.name || ''));
      return riskScore(b) - riskScore(a) || liveRunOfSummary(b.summary) - liveRunOfSummary(a.summary);
    });

    const msAll = state.overview?.milestones || [];
    const hmNowMs = Date.now();
    const homeModel = buildCurrentHomeModel(hmNowMs);
    const hmCatchup = computeHomeCatchup(homeModel, hmNowMs);
    const hmCatchupHtml = hmCatchup ? (() => {
      const doneFilter = { status: 'done', ...(hmCatchup.doneIds.length ? { ids: hmCatchup.doneIds.join(',') } : {}), ...(state.projectId ? { project: state.projectId } : {}) };
      const blkFilter = { status: 'blocked', ...(hmCatchup.blockedIds.length ? { ids: hmCatchup.blockedIds.join(',') } : {}), ...(state.projectId ? { project: state.projectId } : {}) };
      const decFilter = { view: 'inbox', ...(state.projectId ? { project: state.projectId } : {}) };
      const seg = (label, cnt, kind, filterObj) => cnt > 0
        ? `<button type="button" class="btn xs ghost tabular-nums" data-list="${esc(kind)}" data-filter="${esc(encodeRefFilter(filterObj))}">${esc(label)} ${cnt}</button>`
        : `<span class="muted tabular-nums" data-noref="zero" style="font-size:12px;padding:0 4px">${esc(label)} 0</span>`;
      return `<div class="ob-strip" id="hmCatchupStrip" role="region" aria-label="지난 확인 뒤로 바뀐 일" style="gap:8px">
        <div class="ob-strip-left" style="gap:6px;flex-wrap:wrap">
          <span class="badge cyan" data-noref="status-label">지난 확인 뒤로</span>
          ${seg('끝남', hmCatchup.doneCount, 'task', doneFilter)}
          <span class="hm-sep" aria-hidden="true">·</span>
          ${seg('새로 막힘', hmCatchup.blockedCount, 'task', blkFilter)}
          <span class="hm-sep" aria-hidden="true">·</span>
          ${seg('정할 일', hmCatchup.decisionCount, 'decision', decFilter)}
        </div>
        <div class="ob-strip-actions">
          <button type="button" class="btn xs ghost" id="btnDismissHmCatchup" aria-label="지난 확인 요약 닫기" title="확인함">×</button>
        </div>
      </div>`;
    })() : '';
    const ringR = 22, ringC = +(2 * Math.PI * ringR).toFixed(2);

    const hmStatus = homeModel.status;
    const hmStatusCtaHtml = hmStatus.milestoneId
      ? refHtml({ kind: 'milestone', id: hmStatus.milestoneId, label: '목표 보기 →', cls: 'btn sm hm-status-cta' })
      : ((hmStatus.rule === 3 || hmStatus.rule === 4)
        ? `<button type="button" class="btn sm hm-status-cta" data-list="task" data-filter="${esc(encodeRefFilter({ ...(state.projectId ? { project: state.projectId } : {}), ...(hmStatus.rule === 3 ? { status: 'blocked' } : { status: 'verified' }) }))}">할일 보기 →</button>`
        : '');
    const hmStatusSubHtml = (() => {
      if (!hmStatus.subtext) return '';
      let html = esc(hmStatus.subtext);
      if (hmStatus.blockerTaskId && hmStatus.blockerTitle) {
        const rawBlk = esc(hmStatus.blockerTitle);
        const linkBlk = refHtml({ kind: 'task', id: hmStatus.blockerTaskId, label: hmStatus.blockerTitle, cls: 'hm-inline-ref' });
        html = html.replace(rawBlk, linkBlk);
      }
      if (hmStatus.waitingCount > 0 && Array.isArray(hmStatus.waitingTaskIds) && hmStatus.waitingTaskIds.length > 0) {
        const waitTxt = `${hmStatus.waitingCount}개가 움직여요`;
        const linkWait = countHtml({
          kind: 'task',
          filter: {
            ...(hmStatus.milestoneId ? { milestone: hmStatus.milestoneId } : {}),
            ids: hmStatus.waitingTaskIds.join(','),
          },
          count: hmStatus.waitingCount,
          label: waitTxt,
          cls: 'hm-inline-ref',
        });
        html = html.replace(esc(waitTxt), linkWait);
      }
      return `<p class="hm-status-sub">${html}</p>`;
    })();
    const hmStatusHtml = `
      <section class="hm-status tone-${esc(hmStatus.tone)}" role="status" aria-live="polite" aria-label="현재 상태 요약">
        <div class="hm-status-main">
          <span class="hm-status-dot" aria-hidden="true"></span>
          <div class="hm-status-copy">
            <h3 class="hm-status-headline">${esc(hmStatus.headline)}</h3>
            ${hmStatusSubHtml}
          </div>
        </div>
        ${hmStatusCtaHtml ? `<div class="hm-status-acts">${hmStatusCtaHtml}</div>` : ''}
      </section>`;

    const hmWorkingRestCounts = homeModel.workingCounts || {};
    const hmWorkingRestDefs = [
      { label: '신호 없음', key: 'silent', count: hmWorkingRestCounts['신호 없음'] || 0 },
      { label: '막힘', key: 'blocked', count: hmWorkingRestCounts['막힘'] || 0 },
      { label: '검증 기다림', key: 'verify', count: hmWorkingRestCounts['검증 기다림'] || 0 },
      { label: '쉬는 중', key: 'idle', count: hmWorkingRestCounts['쉬는 중'] || 0 },
    ].filter(x => x.count > 0);
    const hmKpiHtml = `
      <section class="kpi-grid-4 hm-kpi-grid" aria-label="핵심 지표 4개">
        ${homeModel.kpis.map(k => {
          const isZero = k.value === 0;
          const isActive = (k.key === 'progress' && prefs.filter === 'done') || (k.key === 'late' && prefs.filter === 'risk');
          const toneCls = k.tone === 'danger' ? 'hm-kpi-danger' : (k.tone === 'warn' ? 'warn' : '');
          const ariaLabel = `${k.label}: ${k.display}${k.sub ? ` (${k.sub})` : ''}`;
          const subHtml = k.key === 'working' && hmWorkingRestDefs.length > 0
            ? `<span class="k-sub hm-working-sub">${hmWorkingRestDefs.map(d => `<button type="button" class="hm-working-sub-btn pt-count" data-hm-working-status="${esc(d.key)}" data-noref-check="ok">${esc(d.label)} <b class="tabular-nums">${d.count}</b></button>`).join('<span class="hm-sep" aria-hidden="true"> · </span>')}</span>`
            : `<span class="k-sub">${esc(k.sub)}</span>`;
          if (k.key === 'working') {
            return `<div class="kpi-card ${toneCls} ${isActive ? 'kpi-active' : ''}" data-hm-kpi-wrap="${esc(k.key)}">
              <button type="button" class="hm-kpi-hit" data-hm-kpi="${esc(k.key)}"${isZero ? ' aria-disabled="true" data-noref="zero" disabled' : ''} aria-label="${esc(ariaLabel)}">
                <span class="k-lbl">${esc(k.label)}</span>
                <span class="k-val tabular-nums" data-noref="parent-hit">${esc(k.display)}</span>
              </button>
              ${subHtml}
            </div>`;
          }
          if (isZero && (k.key === 'late' || k.key === 'inbox')) {
            return `<div class="kpi-card is-zero ${toneCls}" aria-disabled="true" data-noref="zero" aria-label="${esc(ariaLabel)}">
              <span class="k-lbl">${esc(k.label)}</span>
              <span class="k-val tabular-nums" data-noref="zero">${esc(k.display)}</span>
              ${subHtml}
            </div>`;
          }
          return `<div class="kpi-card clickable ${toneCls} ${isActive ? 'kpi-active' : ''}" role="button" tabindex="0" data-hm-kpi="${esc(k.key)}" aria-label="${esc(ariaLabel)}">
            <span class="k-lbl">${esc(k.label)}</span>
            <span class="k-val tabular-nums" data-noref="parent-hit">${esc(k.display)}</span>
            ${subHtml}
          </div>`;
        }).join('')}
      </section>`;

    const hmInboxCountLbl = homeModel.inboxItems.length > 5
      ? `상위 5 / ${homeModel.inboxItems.length}건`
      : (homeModel.inboxHasData ? `${homeModel.inboxItems.length}건` : '집계 없음');
    const hmInboxBodyHtml = homeModel.topInbox.length > 0
      ? renderUnifiedInboxListHtml(homeModel.topInbox, { id: 'homeInboxList' })
      : (!homeModel.inboxHasData
        ? `<div class="hm-inbox-empty">
            <p>확인할 일 집계를 아직 불러오지 못했어요.</p>
            <button type="button" class="btn sm primary" id="btnHmRetryInbox">다시 불러오기</button>
          </div>`
        : `<div class="hm-inbox-empty">
            <p>지금 확인할 일이 없어요.</p>
            <button type="button" class="btn sm" data-list="task"${state.projectId ? ` data-filter="${esc(encodeRefFilter({ project: state.projectId }))}"` : ''}>할일 보드 보기</button>
          </div>`);
    const hmInboxHtml = `
      <section class="hm-inbox" aria-label="확인할 일">
        <div class="hm-inbox-head">
          <div class="hm-inbox-head-left">
            <h3 class="hm-inbox-heading">확인할 일</h3>
            ${homeModel.inboxHasData && homeModel.inboxItems.length > 0
              ? `<button type="button" class="hm-inbox-cnt tabular-nums" data-list="decision" data-filter="${esc(encodeRefFilter({ view: 'inbox', ...(state.projectId ? { project: state.projectId } : {}) }))}" title="확인할 일 전체 보기">${esc(hmInboxCountLbl)}</button>`
              : `<span class="hm-inbox-cnt tabular-nums" data-noref="section-count">${esc(hmInboxCountLbl)}</span>`}
          </div>
          ${homeModel.inboxOverflowCount > 0 ? `<button type="button" class="btn xs ghost" data-list="decision" data-filter="${esc(encodeRefFilter({ view: 'inbox', ...(state.projectId ? { project: state.projectId } : {}) }))}">전체 보기 (+${homeModel.inboxOverflowCount}) →</button>` : ''}
        </div>
        ${hmInboxBodyHtml}
      </section>`;

    const hmMsTone = h => (h === 'late' ? 'danger' : (h === 'at_risk' ? 'warn' : (h === 'done' ? 'ok' : (h === 'on_track' ? 'info' : 'muted'))));
    const hmSegStatusMap = { done: 'done', active: 'running', verify: 'verifying|verified', blocked: 'blocked', todo: 'todo' };
    const hmMsList = Array.isArray(homeModel.milestones) ? homeModel.milestones : [];
    const hmMsActive = hmMsList.filter(ms => ms.health !== 'done');
    const hmMsDone = hmMsList.filter(ms => ms.health === 'done');
    const hmMsShowAll = Boolean(state.hmShowAllMilestones);
    const hmMsActiveShown = hmMsShowAll ? hmMsActive : hmMsActive.slice(0, 6);
    const hmMsHiddenCnt = Math.max(0, hmMsActive.length - hmMsActiveShown.length);
    const renderHmMsRow = ms => {
      const barHtml = ms.isEmpty
        ? `<div class="hm-ms-bar is-empty" role="img" aria-label="${esc(ms.summaryAria)}" title="${esc(ms.summaryAria)}"><span class="hm-ms-empty-txt">할일 없음</span></div>`
        : `<div class="hm-ms-bar" role="img" aria-label="${esc(ms.summaryAria)}" title="${esc(ms.summaryAria)}">${ms.segmentList.filter(seg => seg.count > 0).map(seg => `<span class="hm-ms-seg seg-${esc(seg.key)}" style="width:${seg.pct.toFixed(2)}%" title="${esc(`${seg.label} ${seg.count}개`)}"></span>`).join('')}</div>`;
      const timelineHtml = ms.timeline
        ? `<div class="hm-ms-timeline" aria-label="기간 일정 ${esc(ms.timeline.startLabel)}부터 ${esc(ms.timeline.dueLabel)}까지">
            <span class="hm-ms-tl-edge">${esc(ms.timeline.startLabel)}</span>
            <div class="hm-ms-tl-track">
              <span class="hm-ms-tl-elapsed" style="width:${ms.timeline.todayPct.toFixed(1)}%"></span>
              <span class="hm-ms-today" style="left:${ms.timeline.todayPct.toFixed(1)}%" title="오늘"><i class="hm-ms-today-lbl">오늘</i></span>
            </div>
            <span class="hm-ms-tl-edge">${esc(ms.timeline.dueLabel)}</span>
          </div>`
        : '';
      const countsHtml = ms.isEmpty
        ? `<span class="hm-ms-meta-empty" data-noref="empty">할일 없음</span>`
        : `<div class="hm-ms-legend">${ms.segmentList.map(seg => {
            const stFilter = hmSegStatusMap[seg.key] || seg.key;
            const filterObj = { milestone: ms.milestoneId || '', status: stFilter };
            if (ms.projectId) filterObj.project = ms.projectId;
            return `<span class="hm-ms-leg-item${seg.count === 0 ? ' is-zero' : ''}"><i class="hm-leg-dot seg-${esc(seg.key)}" aria-hidden="true"></i>${countHtml({ kind: 'task', filter: filterObj, count: seg.count, label: `${seg.label} ${seg.count}`, cls: 'hm-seg-cnt-btn' })}</span>`;
          }).join('')}</div>`;
      const rightMeta = ms.isEmpty
        ? `<span class="hm-ms-pct tabular-nums" data-noref="empty">—</span>`
        : `<span class="hm-ms-pct tabular-nums">${ms.pct}%</span>${countHtml({ kind: 'task', filter: { milestone: ms.milestoneId || '', status: 'done', ...(ms.projectId ? { project: ms.projectId } : {}) }, count: ms.done, label: `${ms.done}/${ms.total}`, cls: 'hm-ms-frac tabular-nums' })}`;
      const titleBtn = ms.milestoneId
        ? refHtml({ kind: 'milestone', id: ms.milestoneId, label: ms.label, cls: 'hm-ms-title pt-ref-title', title: `${ms.label} 열기` })
        : `<span class="hm-ms-title" title="${esc(ms.label)}" data-noref="no-id">${esc(ms.label)}</span>`;
      return `<div class="hm-ms-row" data-hm-ms-id="${esc(ms.milestoneId || '')}">
        <div class="hm-ms-top">
          <div class="hm-ms-title-grp">
            <span class="hm-kind-pill sm tone-${esc(hmMsTone(ms.health))}" data-noref="status-label">${esc(ms.healthLabel)}</span>
            ${titleBtn}
          </div>
          <div class="hm-ms-due tabular-nums">
            <span${ms.dueExactTitle ? ` title="${esc(ms.dueExactTitle)}"` : ''}>${esc(ms.dueLabel)}</span>
            ${ms.dDayLabel ? `<span class="hm-ms-dday tone-${esc(hmMsTone(ms.health))}"${ms.dueExactTitle ? ` title="${esc(ms.dueExactTitle)}"` : ''}>${esc(ms.dDayLabel)}</span>` : ''}
            ${rightMeta}
          </div>
        </div>
        ${barHtml}
        ${timelineHtml}
        ${ms.dueChangeLabel ? `<div class="hm-ms-due-change">${esc(ms.dueChangeLabel)}</div>` : ''}
        ${countsHtml}
      </div>`;
    };
    const hmMilestonesBodyHtml = !homeModel.hasData
      ? `<div class="hm-inbox-empty"><p>목표 정보를 아직 불러오지 못했어요.</p></div>`
      : (hmMsList.length === 0
        ? `<div class="hm-inbox-empty"><p>등록된 목표가 없어요.</p><button type="button" class="btn sm" data-home-jump="wbs">목표·WBS 열기</button></div>`
        : `<div class="hm-ms-list">
            ${hmMsActiveShown.map(renderHmMsRow).join('')}
          </div>
          ${hmMsHiddenCnt > 0 || (hmMsShowAll && hmMsActive.length > 6) ? `<button type="button" class="btn xs ghost hm-ms-more-btn" id="btnHmToggleMsAll">${hmMsShowAll ? '접기' : `모두 보기 (${hmMsActive.length}개)`}</button>` : ''}
          ${hmMsDone.length > 0 ? `<details class="hm-ms-done-fold"><summary>끝난 목표 ${hmMsDone.length}개</summary><div class="hm-ms-list">${hmMsDone.map(renderHmMsRow).join('')}</div></details>` : ''}`);
    const hmMilestonesHtml = `
      <section class="hm-card hm-milestones" aria-label="목표와 일정">
        <div class="hm-card-head">
          <div class="hm-inbox-head-left">
            <h3 class="hm-inbox-heading">목표와 일정</h3>
            ${homeModel.hasData && hmMsList.length > 0
              ? `<button type="button" class="hm-inbox-cnt tabular-nums" data-list="milestone"${state.projectId ? ` data-filter="${esc(encodeRefFilter({ project: state.projectId }))}"` : ''} title="목표 전체 보기">${hmMsList.length}개</button>`
              : `<span class="hm-inbox-cnt tabular-nums" data-noref="section-count">${homeModel.hasData ? `${hmMsList.length}개` : '집계 없음'}</span>`}
          </div>
          <button type="button" class="btn xs ghost" data-list="milestone"${state.projectId ? ` data-filter="${esc(encodeRefFilter({ project: state.projectId }))}"` : ''}>전체 일정 →</button>
        </div>
        ${hmMilestonesBodyHtml}
      </section>`;

    const hmFlow = homeModel.flow;
    const renderHmFlowSvg = fl => {
      if (!fl || !fl.hasPoints) return '';
      const W = 320;
      const H = 128;
      const padL = 28;
      const padR = 10;
      const padT = 12;
      const padB = 24;
      const plotW = W - padL - padR;
      const plotH = H - padT - padB;
      const n = fl.days.length;
      const yMax = Math.max(1, fl.maxVal || 1);
      const xOf = i => (n <= 1 ? padL + plotW / 2 : padL + (i / (n - 1)) * plotW);
      const yOf = v => padT + plotH - (Math.max(0, v) / yMax) * plotH;
      const totalPts = fl.days.map((d, i) => `${xOf(i).toFixed(1)},${yOf(d.total).toFixed(1)}`).join(' ');
      const donePts = fl.days.map((d, i) => `${xOf(i).toFixed(1)},${yOf(d.done).toFixed(1)}`).join(' ');
      const areaDone = `${xOf(0).toFixed(1)},${(padT + plotH).toFixed(1)} ${donePts} ${xOf(n - 1).toFixed(1)},${(padT + plotH).toFixed(1)}`;
      const fmtTick = dateStr => {
        const parts = String(dateStr || '').split('-');
        if (parts.length === 3) return `${Number(parts[1])}/${Number(parts[2])}`;
        return String(dateStr || '');
      };
      const midIdx = Math.floor((n - 1) / 2);
      const tickIdxs = n <= 1 ? [0] : (n === 2 ? [0, 1] : [0, midIdx, n - 1]);
      const midVal = Math.round(yMax / 2);
      const latest = fl.latest;
      const aria = latest
        ? `지난 ${n}일 진척: 전체 ${latest.total}개 중 끝남 ${latest.done}개`
        : `지난 ${n}일 진척 차트`;
      return `<svg class="hm-flow-svg" viewBox="0 0 ${W} ${H}" role="img" aria-label="${esc(aria)}">
        <title>${esc(aria)}</title>
        <line x1="${padL}" y1="${padT}" x2="${W - padR}" y2="${padT}" class="hm-flow-grid"/>
        <line x1="${padL}" y1="${yOf(midVal).toFixed(1)}" x2="${W - padR}" y2="${yOf(midVal).toFixed(1)}" class="hm-flow-grid is-dashed"/>
        <line x1="${padL}" y1="${padT + plotH}" x2="${W - padR}" y2="${padT + plotH}" class="hm-flow-axis"/>
        <text x="${padL - 5}" y="${padT + 3}" text-anchor="end" class="hm-flow-tick">${yMax}</text>
        <text x="${padL - 5}" y="${padT + plotH + 3}" text-anchor="end" class="hm-flow-tick">0</text>
        <polygon points="${areaDone}" class="hm-flow-done-fill"/>
        <polyline points="${totalPts}" class="hm-flow-line-total"/>
        <polyline points="${donePts}" class="hm-flow-line-done"/>
        ${tickIdxs.map(i => `<text x="${xOf(i).toFixed(1)}" y="${H - 6}" text-anchor="${i === 0 ? 'start' : (i === n - 1 ? 'end' : 'middle')}" class="hm-flow-tick">${esc(fmtTick(fl.days[i].date))}</text>`).join('')}
        ${latest ? `<circle cx="${xOf(n - 1).toFixed(1)}" cy="${yOf(latest.total).toFixed(1)}" r="2.8" class="hm-flow-dot-total"/>` : ''}
        ${latest ? `<circle cx="${xOf(n - 1).toFixed(1)}" cy="${yOf(latest.done).toFixed(1)}" r="3.2" class="hm-flow-dot-done"/>` : ''}
      </svg>`;
    };
    const hmFlowBodyHtml = !hmFlow
      ? `<div class="hm-flow-empty">
          <p>진척 기록을 불러올 수 없어요</p>
          <button type="button" class="btn sm" id="btnHmRetryFlow">다시 불러오기</button>
        </div>`
      : (!hmFlow.hasEnoughHistory
        ? `<div class="hm-flow-empty">
            <p>내일부터 흐름이 보여요</p>
          </div>`
        : `<div class="hm-flow-stats">
            <div class="hm-flow-stat">
              <span>지난 7일 완료</span>
              <b class="tabular-nums">${hmFlow.last7.done !== null ? `${hmFlow.last7.done}개` : '—'}</b>
            </div>
            <div class="hm-flow-stat">
              <span>새로 생김</span>
              <b class="tabular-nums">${hmFlow.last7.created !== null ? `${hmFlow.last7.created}개` : '—'}</b>
            </div>
            ${hmFlow.latest ? `<div class="hm-flow-stat">
              <span>현재 끝남</span>
              <b class="tabular-nums">${hmFlow.latest.done}/${hmFlow.latest.total}</b>
            </div>` : ''}
          </div>
          <div class="hm-flow-chart-wrap">${renderHmFlowSvg(hmFlow)}</div>
          <div class="hm-flow-legend">
            <span><i class="hm-leg-line total" aria-hidden="true"></i>전체 할일</span>
            <span><i class="hm-leg-line done" aria-hidden="true"></i>끝난 할일</span>
          </div>`);
    const hmFlowHtml = `
      <section class="hm-card hm-flow" aria-label="지난 2주 진척">
        <div class="hm-card-head">
          <div class="hm-inbox-head-left">
            <h3 class="hm-inbox-heading">지난 2주 진척</h3>
            ${hmFlow && hmFlow.hasPoints ? `<span class="hm-inbox-cnt tabular-nums" data-noref="section-count">${hmFlow.days.length}일</span>` : ''}
          </div>
        </div>
        ${hmFlowBodyHtml}
      </section>`;

    const hmParticipants = Array.isArray(homeModel.participants) ? homeModel.participants : [];
    const hmOverlaps = Array.isArray(homeModel.possibleOverlaps) ? homeModel.possibleOverlaps : [];
    const hmUnassignedCnt = homeModel.unassignedReadyCount;
    const hmUnassignedList = Array.isArray(homeModel.unassignedReadyTasks) ? homeModel.unassignedReadyTasks : [];
    const hmOverlapHtml = hmOverlaps.length > 0
      ? `<div class="hm-overlap-list" role="note" aria-label="겹칠 수 있는 할일">
          ${hmOverlaps.map(ov => `<button type="button" class="hm-overlap-note pt-ref-block" data-list="task" data-filter="${esc(encodeRefFilter({ area: ov.areaId, ids: (ov.taskIds || []).join(',') }))}">
            <span class="hm-kind-pill sm tone-warn">겹칠 수 있어요</span>
            <span class="hm-overlap-txt">${esc(ov.summary)}</span>
          </button>`).join('')}
        </div>`
      : '';
    const hmPeopleBodyHtml = hmParticipants.length === 0
      ? `<div class="hm-inbox-empty"><p>연결된 참여자가 없어요.</p><button type="button" class="btn sm" data-home-jump="devices">팀 화면 열기</button></div>`
      : `<div class="hm-people-wrap">
          <table class="hm-people-table">
            <thead>
              <tr>
                <th>이름</th>
                <th>컴퓨터 / 초대</th>
                <th>하는 일 · 마지막 말</th>
                <th>상태</th>
                <th class="num">마지막 신호</th>
                <th class="num">동작</th>
              </tr>
            </thead>
            <tbody>
              ${hmParticipants.map(p => {
                const personRefId = p.refId || p.name;
                const devRefId = p.hostId || '';
                const nameCell = refHtml({ kind: 'person', id: personRefId, label: p.name, cls: 'hm-person-name pt-ref-title' });
                const showComp = p.showComputer !== undefined
                  ? Boolean(p.showComputer)
                  : Boolean(p.computer && String(p.computer).trim().toLowerCase() !== String(p.name || '').trim().toLowerCase());
                const compCell = !showComp
                  ? ''
                  : (devRefId
                    ? refHtml({ kind: 'device', id: devRefId, label: p.computer, cls: 'hm-person-comp pt-ref-link' })
                    : `<span class="hm-person-comp" data-noref="no-device">${esc(p.computer)}</span>`);
                const moreAssigneeFilter = p.kind === 'human'
                  ? `human:${personRefId}`
                  : (p.hostId ? `agent:${personRefId}` : personRefId);
                const noteText = String(p.lastNote || '').trim() || '아직 남긴 말이 없어요';
                const noteTrunc = noteText.length > 96 ? `${noteText.slice(0, 95)}…` : noteText;
                const noteTip = p.lastNoteExactTitle ? `${noteText} (${p.lastNoteExactTitle})` : noteText;
                const noteHtml = `<div class="hm-person-note${p.hasLastNote ? '' : ' is-empty'}" title="${esc(noteTip)}">${esc(noteTrunc)}</div>`;
                const workCell = p.currentTaskId
                  ? `${refHtml({ kind: 'task', id: p.currentTaskId, label: p.currentTaskTitle || p.currentWork, cls: 'hm-work-link' })}${p.activeCount > 1 ? ` ${countHtml({ kind: 'task', filter: { assignee: moreAssigneeFilter }, count: p.activeCount, label: `그 밖에 ${p.activeCount - 1}개`, cls: 'hm-work-more tabular-nums' })}` : ''}${noteHtml}`
                  : `<span class="muted" data-noref="idle">${esc(p.currentWork)}</span>${noteHtml}`;
                const statusCell = refHtml({ kind: 'person', id: personRefId, label: p.statusLabel, cls: `hm-kind-pill sm tone-${p.statusTone}` });
                const sigTitleAttr = p.lastSignalTitle ? ` title="${esc(p.lastSignalTitle)}"` : '';
                const sigCell = devRefId
                  ? `<span${sigTitleAttr}>${refHtml({ kind: 'device', id: devRefId, label: p.lastSignal, cls: 'hm-person-sig tabular-nums pt-ref-link' })}</span>`
                  : `<span class="hm-person-sig tabular-nums" data-noref="human"${sigTitleAttr}>${esc(p.lastSignal)}</span>`;
                const actBtnLabel = (p.statusLabel === '신호 없음' || p.statusLabel === '막힘') ? '확인하기' : (p.currentTaskId ? '보기' : '자세히');
                const actBtnHtml = p.currentTaskId
                  ? refHtml({ kind: 'task', id: p.currentTaskId, label: actBtnLabel, cls: 'btn xs ghost hm-person-act', title: `${p.name} · ${p.currentTaskTitle || '할일'} ${actBtnLabel}` })
                  : (devRefId
                    ? refHtml({ kind: 'device', id: devRefId, label: actBtnLabel, cls: 'btn xs ghost hm-person-act', title: `${p.name} 장치 ${actBtnLabel}` })
                    : refHtml({ kind: 'person', id: personRefId, label: actBtnLabel, cls: 'btn xs ghost hm-person-act', title: `${p.name} ${actBtnLabel}` }));
                return `<tr class="hm-person-row" data-hm-person-kind="${esc(p.kind)}">
                  <td data-label="이름">
                    ${nameCell}
                    ${p.kind === 'human' ? '<span class="hm-person-tag" data-noref="role-tag">사람</span>' : ''}
                  </td>
                  <td data-label="컴퓨터 / 초대"${showComp ? '' : ' class="hm-person-comp-empty"'}>${compCell}</td>
                  <td data-label="하는 일 · 마지막 말" class="hm-person-work">${workCell}</td>
                  <td data-label="상태">${statusCell}</td>
                  <td data-label="마지막 신호" class="num">${sigCell}</td>
                  <td data-label="동작" class="num">${actBtnHtml}</td>
                </tr>`;
              }).join('')}
            </tbody>
          </table>
        </div>`;
    const hmUnassignedFilter = {
      assignee: '__unassigned__',
      host: '__unassigned__',
      status: 'queued|requeued',
      ...(hmUnassignedList.length > 0 ? { ids: hmUnassignedList.map(t => t.taskId).filter(Boolean).join(',') } : {}),
      ...(state.projectId ? { project: state.projectId } : {})
    };
    const hmUnassignedHtml = hmUnassignedCnt !== null
      ? `<div class="hm-unassigned-strip">
          <div class="hm-unassigned-left">
            <span class="hm-unassigned-lbl">맡은 쪽 없는 할일</span>
            ${countHtml({ kind: 'task', filter: hmUnassignedFilter, count: hmUnassignedCnt, label: `${hmUnassignedCnt}개`, cls: 'hm-unassigned-cnt tabular-nums' })}
            ${hmUnassignedCnt > 0 ? `<div class="hm-unassigned-chips">${hmUnassignedList.slice(0, 3).map(t => refHtml({ kind: 'task', id: t.taskId, label: t.title, cls: 'hm-unassigned-chip' })).join('')}${hmUnassignedCnt > 3 ? countHtml({ kind: 'task', filter: hmUnassignedFilter, count: hmUnassignedCnt, label: `그 밖에 ${hmUnassignedCnt - 3}개`, cls: 'hm-unassigned-more tabular-nums' }) : ''}</div>` : `<span class="hm-unassigned-none" data-noref="empty">바로 시작할 수 있는 미배정 할일이 없어요</span>`}
          </div>
          ${hmUnassignedCnt > 0 ? `<button type="button" class="btn xs ghost" data-list="task" data-filter="${esc(encodeRefFilter(hmUnassignedFilter))}">할일 배정 →</button>` : ''}
        </div>`
      : '';
    const { idleTarget: hmIdleTarget, overloadAgent: hmOverloadAgent } = computeIdleAndOverload();
    const hmIdlePairHtml = (hmUnassignedCnt > 0 && hmIdleTarget)
      ? `<div class="hm-unassigned-strip" id="hmIdlePairStrip" role="region" aria-label="손이 빈 쪽과 할일 짝짓기" style="border-top:1px solid var(--border);margin-top:6px;padding-top:8px">
          <div class="hm-unassigned-left">
            <span class="hm-unassigned-lbl tabular-nums">지금 맡길 수 있는 할일 ${hmUnassignedCnt}개 · 손이 빈 쪽 ${hmIdleTarget.peerId ? refHtml({ kind: 'person', id: hmIdleTarget.peerId, label: hmIdleTarget.name, cls: 'pt-ref-link' }) : (hmIdleTarget.hostId ? refHtml({ kind: 'device', id: hmIdleTarget.hostId, label: hmIdleTarget.name, cls: 'pt-ref-link' }) : esc(hmIdleTarget.name))}</span>
          </div>
          <button type="button" class="btn xs primary" id="btnHmPairAssign">맡기기</button>
        </div>`
      : '';
    const hmOverloadHtml = hmOverloadAgent
      ? `<div class="hm-unassigned-strip" id="hmOverloadNote" role="note" aria-label="과부하 알림" style="border-top:1px solid var(--border);margin-top:6px;padding-top:8px">
          <div class="hm-unassigned-left">
            <span class="hm-kind-pill sm tone-warn" data-noref="status-label">주의</span>
            <span class="hm-unassigned-lbl tabular-nums">${refHtml({ kind: 'person', id: hmOverloadAgent.peerId, label: hmOverloadAgent.name, cls: 'pt-ref-link' })} 쪽이 지금 할일 ${hmOverloadAgent.count}개를 맡고 있어요</span>
          </div>
        </div>`
      : '';
    const hmPeopleHtml = `
      <section class="hm-card hm-people" aria-label="누가 무엇을">
        <div class="hm-card-head">
          <div class="hm-inbox-head-left">
            <h3 class="hm-inbox-heading">누가 무엇을</h3>
            ${hmParticipants.length > 0
              ? `<button type="button" class="hm-inbox-cnt tabular-nums" data-list="person"${state.projectId ? ` data-filter="${esc(encodeRefFilter({ project: state.projectId }))}"` : ''} title="참여자 전체 보기">${hmParticipants.length}명</button>`
              : `<span class="hm-inbox-cnt tabular-nums" data-noref="section-count">${hmParticipants.length}명</span>`}
          </div>
          <button type="button" class="btn xs ghost" data-home-jump="devices">팀 →</button>
        </div>
        ${hmOverlapHtml}
        ${hmPeopleBodyHtml}
        ${hmUnassignedHtml}
        ${hmIdlePairHtml}
        ${hmOverloadHtml}
      </section>`;

    const hmPr3GridHtml = `
      <div class="hm-pr3-grid">
        ${hmMilestonesHtml}
        ${hmFlowHtml}
        ${hmPeopleHtml}
      </div>`;

    const sparkBarHtml = s => {
      const tot = Math.max(1, s.task_total || 0);
      const d = Math.round(((s.task_done || 0) / tot) * 100);
      const liveRun = liveRunOfSummary(s);
      const r = Math.round((liveRun / tot) * 100);
      const blk = Math.round(((s.task_blocked || 0) / tot) * 100);
      const q = Math.max(0, 100 - d - r - blk);
      const tip = `완료 ${s.task_done || 0} · 실행 ${liveRun} · 차단 ${s.task_blocked || 0} · 대기 ${Math.max(0, (s.task_total || 0) - (s.task_done || 0) - liveRun - (s.task_blocked || 0))}`;
      return `<div class="pf-spark" title="${esc(tip)}" aria-label="${esc(tip)}">${d ? `<span class="pf-spark-seg done" style="width:${d}%"></span>` : ''}${r ? `<span class="pf-spark-seg run" style="width:${r}%"></span>` : ''}${blk ? `<span class="pf-spark-seg blk" style="width:${blk}%"></span>` : ''}${q ? `<span class="pf-spark-seg q" style="width:${q}%"></span>` : ''}</div>`;
    };

    const emptyHtml = state.projects.length === 0
      ? renderEmptyCoachingBox({
          title: '아직 등록된 프로젝트가 없습니다',
          hint: '첫 GitHub 저장소나 로컬 워크스페이스를 연결하면 에이전트 과제와 영역 관제를 바로 시작할 수 있습니다.',
          ctaId: 'btnPfEmptyNewProj',
          ctaLabel: '+ 새 프로젝트 등록',
          guideTab: 'quickstart'
        })
      : renderEmptyCoachingBox({
          title: '조건에 맞는 프로젝트가 없습니다',
          hint: `현재 필터(${prefs.filter})${state.search ? ` 또는 검색어(“${state.search}”)` : ''}와 일치하는 프로젝트가 0건입니다.`,
          ctaId: 'btnPfClearFilters',
          ctaLabel: '필터 초기화',
          guideTab: 'quickstart'
        });

    // v0.2.8 item 3 & 8: 프로젝트 카드별 단일 확인할 일 수 계산 + 선택 시 다른 카드 접기
    const projInboxCountMap = new Map();
    projs.forEach(p => {
      if (!p || !p.project_id) return;
      const pm = buildCurrentHomeModel(Date.now(), p.project_id);
      const cnt = pm && pm.kpiMap && pm.kpiMap.inboxCount !== null ? pm.kpiMap.inboxCount : pm.inboxItems.length;
      projInboxCountMap.set(p.project_id, cnt);
    });
    const renderProjCard = p => {
      const s = p.summary || {};
      const pct = readHubProgress(s, { doneKey: 'task_done', totalKey: 'task_total' }).pct;
      const inspOpen = isMobileViewport()
        ? Boolean(document.getElementById('rightInspector')?.classList.contains('mob-open'))
        : Boolean(state.desktopInspOpen);
      const isInspecting = inspOpen && state.selected?.type === 'project' && state.selected?.id === p.project_id;
      const pinned = prefs.pinned.has(p.project_id);
      const act = getProjectLiveActivity(p);
      const projInboxCnt = projInboxCountMap.has(p.project_id) ? projInboxCountMap.get(p.project_id) : (s.inbox_count || 0);

      const pMs = pickNearestIncompleteMilestone(msAll.filter(m => m.project_id === p.project_id));
      let dDayTxt = `목표 ${s.milestone_count || 0}개`;
      let dDayTitle = dDayTxt;
      if (pMs) {
        const pmh = resolveMilestoneHealth(pMs);
        const msLbl = fmtMilestoneLabel(pMs, 22, { compactShortId: true });
        const dTag = fmtMilestoneHealthDelta(pMs) || (pmh.health === 'at_risk' ? '늦어질 수 있음' : '');
        if (dTag) {
          dDayTxt = `${msLbl} ${dTag}`;
          dDayTitle = `${pMs.title || pMs.milestone_id} · ${dTag}${pmh.reasons.length ? ` · ${pmh.reasons.join(' · ')}` : ''}`;
        } else {
          dDayTxt = msLbl;
          dDayTitle = `${pMs.title || pMs.milestone_id}`;
        }
      }
      const runCnt = liveRunOfProject(p);
      const doneCnt = s.task_done || 0;
      const blockedCnt = s.task_blocked || 0;
      const openPrCnt = s.open_pr_count || 0;
      const rt = s.repo_todos;
      const rtHas = Boolean(rt && rt.total > 0);
      const rtIsGh = Boolean(rtHas && rt.source === 'github');
      const rtOpenItems = rtHas && Array.isArray(rt.open_items) ? rt.open_items : [];
      const rtExpanded = state.pfExpandedTodos.has(p.project_id);
      const rtSourcesTxt = rtHas ? (rt.sources || []).map(x => `${x.path} ${x.done}/${x.total}`).join(', ') : '';
      const rtTitle = rtHas
        ? `${rtIsGh ? 'GitHub 원격 TODO' : '로컬 TODO'} (${rt.done}/${rt.total})${rtSourcesTxt ? ` · ${rtSourcesTxt}` : ''}`
        : '';
      const pfProfile = parseProjectDescription(p.description);
      const pfTagMap = new Map(pfProfile.rows.map(r => [r.key, r.value]));
      // v0.2.8 item 8: 비어 있는 "작품 —", "신청 ID —" 행 제거
      const pfBriefRows = [
        { key: '개요', value: pfTagMap.get('개요') || pfProfile.plain || '' },
        { key: '작품', value: pfTagMap.get('작품') || pfTagMap.get('아이디어') || '' },
        { key: '신청 ID', value: pfTagMap.get('신청 ID') || '' },
      ].filter(r => Boolean(String(r.value || '').trim()));
      const pfTaggedDeploy = (pfTagMap.get('배포') || '').trim();
      const pfTaggedDeployUrl = /^https?:\/\/\S+$/i.test(pfTaggedDeploy) ? pfTaggedDeploy : '';
      const pfDeployUrl = safeHttpUrl(p.deploy_url || pfTaggedDeployUrl);
      const pfTaggedStatus = pfTagMap.get('상태') || '';
      const pfOp = projectOperationalStatus(p, pfTaggedStatus);
      const pfSubFull = `${p.repo} · ${p.default_branch} · ${pfOp.label}`;
      // v0.2.8 item 8: 비어 있는 "squash · CI 미설정" 제거
      const pfEnvPart = String(p.deploy_env || '').trim();
      const pfMetaParts = [];
      if (pMs && pMs.milestone_id) {
        pfMetaParts.push(refHtml({ kind: 'milestone', id: pMs.milestone_id, label: clipCardText(dDayTxt, 18), cls: 'pf-meta-jump', title: dDayTitle }));
      } else if ((s.milestone_count || 0) > 0) {
        pfMetaParts.push(countHtml({ kind: 'milestone', filter: { project: p.project_id }, count: s.milestone_count, label: `목표 ${s.milestone_count}개`, cls: 'pf-meta-jump' }));
      }
      if (runCnt > 0) {
        pfMetaParts.push(countHtml({ kind: 'person', filter: { project: p.project_id, status: 'working' }, count: runCnt, label: `에이전트 ${runCnt}명`, cls: 'pf-meta-jump' }));
      }
      if (pfEnvPart) pfMetaParts.push(esc(clipCardText(pfEnvPart, 12)));
      if (p.ci_ready) pfMetaParts.push('CI 연결됨');

      const blockedBadgeHtml = blockedCnt > 0
        ? countHtml({ kind: 'task', filter: { project: p.project_id, status: 'blocked' }, count: blockedCnt, label: `막힘 ${blockedCnt}`, cls: 'badge danger' })
        : ((s.drift_count || 0) > 0 ? `<span class="badge warn" data-noref="drift">지연 ${s.drift_count}</span>` : '');

      const metricCell = ({ kind, filter, count, display, label, title, isLive = false }) => {
        if (!count || count <= 0) {
          return `<div class="mini-cell is-zero" aria-disabled="true" data-noref="zero" title="${esc(title)}"><b class="tabular-nums">${display}</b><span>${esc(label)}</span></div>`;
        }
        return `<button type="button" class="mini-cell${isLive ? ' is-live' : ''}" data-list="${esc(kind)}" data-filter="${esc(encodeRefFilter(filter))}" title="${esc(title)}"><b class="tabular-nums">${isLive ? '<span class="pf-spinner xs" aria-hidden="true"></span>' : ''}${display}</b><span>${esc(label)}</span></button>`;
      };

      return `
        <article class="amos-card pf-card ${isInspecting ? 'is-inspecting' : ''}" data-proj-card="${esc(p.project_id)}" style="cursor:pointer">
          <div class="amos-head">
            <div class="pf-card-head-col" style="min-width:0;flex:1">
              <div class="pf-card-top-row">
                <button type="button" class="pf-pin-btn ${pinned ? 'pinned' : ''}" data-pin-proj="${esc(p.project_id)}" title="${pinned ? '즐겨찾기 해제' : '상단 고정'}" aria-label="프로젝트 상단 고정 토글">${pinned ? '★' : '☆'}</button>
                <span class="traffic-pill ${act.pillCls}" title="${esc(act.title)}" data-noref="status-label">${act.spinning ? '<span class="pf-spinner" aria-hidden="true"></span>' : `<span class="dot ${act.dotCls}" aria-hidden="true"></span>`}${esc(act.label)}</span>
                ${blockedBadgeHtml}
                ${isInspecting ? '<span class="badge pf-inspect-badge pf-badge-extra" data-noref="status-label">열람 중</span>' : ''}
                <span class="pf-mob-pct tabular-nums">${pct}%</span>
              </div>
              <div class="amos-title pf-title" title="${esc(p.name)}">${refHtml({ kind: 'project', id: p.project_id, label: clipCardText(p.name, 26), cls: 'pt-ref-title' })}</div>
              <div class="amos-sub pf-sub-row">
                <span class="pf-sub-txt" title="${esc(pfSubFull)}">${esc(clipCardText(pfSubFull, 30))}</span>
                ${(isSafeGithubSlug(p.repo) || pfDeployUrl) ? `<span class="pf-sub-links">${isSafeGithubSlug(p.repo) ? `<a class="pf-gh-link" href="https://github.com/${encodeURI(p.repo.trim())}" target="_blank" rel="noopener noreferrer" title="GitHub 저장소 열기" onclick="event.stopPropagation()">GH ↗</a>` : ''}${pfDeployUrl ? `<a class="pf-deploy-live-badge" href="${esc(pfDeployUrl)}" target="_blank" rel="noopener noreferrer" title="실제 배포 URL 열기" onclick="event.stopPropagation()">배포 ↗</a>` : ''}</span>` : ''}
              </div>
            </div>
            <div class="w2-pf-pct-head" title="진척률 ${pct}% (${doneCnt}/${s.task_total || 0})">
              <span class="tabular-nums">${pct}%</span>
              <small class="tabular-nums">${doneCnt}/${s.task_total || 0} 완료</small>
            </div>
          </div>

          ${pfBriefRows.length ? `<div class="pf-kv-list">${pfBriefRows.map(row => `<div class="pf-kv-row"><span class="pf-kv-k">${esc(row.key)}</span><span class="pf-kv-v" title="${esc(row.value)}">${esc(clipCardText(row.value, 28))}</span></div>`).join('')}</div>` : ''}

          ${sparkBarHtml(s)}

          <div class="mini-4">
            ${metricCell({ kind: 'task', filter: { project: p.project_id, status: 'done' }, count: doneCnt, display: `${doneCnt}/${s.task_total || 0}`, label: '완료', title: '끝난 할일 보기' })}
            ${metricCell({ kind: 'task', filter: { project: p.project_id, status: 'running' }, count: runCnt, display: `${runCnt}`, label: '하는 중', title: act.title, isLive: act.spinning })}
            ${metricCell({ kind: 'pr', filter: { project: p.project_id }, count: openPrCnt, display: `${openPrCnt}`, label: 'PR', title: '이 프로젝트의 열린 PR 보기' })}
            ${metricCell({ kind: 'decision', filter: { project: p.project_id, view: 'inbox' }, count: projInboxCnt, display: `${projInboxCnt}`, label: '확인할 일', title: '이 프로젝트의 확인할 일 보기' })}
          </div>

          ${(pfMetaParts.length || rtHas || (s.telemetry && ((s.telemetry.total_cost_usd || 0) > 0 || (s.telemetry.total_input_tokens || 0) > 0 || (s.telemetry.total_output_tokens || 0) > 0))) ? `
          <div class="pf-card-badges w2-pf-meta-line">
            ${pfMetaParts.length ? `<span class="pf-meta-txt">${pfMetaParts.join(' · ')}</span>` : ''}
            ${rtHas ? (rtOpenItems.length ? `<button type="button" class="badge cyan tabular-nums" data-toggle-todo="${esc(p.project_id)}" aria-expanded="${rtExpanded ? 'true' : 'false'}" title="${esc(rtTitle)}" style="cursor:pointer">TODO ${Number(rt.done) || 0}/${Number(rt.total) || 0} ${rtExpanded ? '▴' : '▾'}</button>` : `<span class="muted tabular-nums" data-noref="todo-count" title="${esc(rtTitle)}">· TODO ${Number(rt.done) || 0}/${Number(rt.total) || 0}</span>`) : ''}
            ${(s.telemetry && ((s.telemetry.total_cost_usd || 0) > 0 || (s.telemetry.total_input_tokens || 0) > 0 || (s.telemetry.total_output_tokens || 0) > 0)) ? `<span class="muted tabular-nums" data-noref="telemetry" title="dgate 워커 토큰·비용 집계">· ${esc(fmtUsd(s.telemetry.total_cost_usd))}</span>` : ''}
          </div>` : ''}

          ${rtExpanded && rtOpenItems.length ? `
            <div class="pf-todo-drawer">
              <div class="pf-todo-hdr">미완료 TODO 미리보기 (${rtOpenItems.length}건)</div>
              ${rtOpenItems.slice(0, 5).map(it => `<div class="pf-todo-line"><code>□</code><span>${esc(typeof it === 'string' ? it : (it.text || it.title || ''))}</span></div>`).join('')}
            </div>
          ` : ''}

          <div class="amos-foot">
            <button class="btn sm primary" data-open-ws="${esc(p.project_id)}">목표·일정 보기</button>
            ${rtHas && rtOpenItems.length ? `<button type="button" class="btn sm mob-only" data-toggle-todo-foot="${esc(p.project_id)}" aria-expanded="${rtExpanded ? 'true' : 'false'}" aria-label="TODO 미리보기">TODO</button>` : ''}
            <button class="btn sm" data-edit-proj="${esc(p.project_id)}">관리</button>
            <button type="button" class="btn sm mob-pf-more mob-only" data-edit-proj="${esc(p.project_id)}" aria-label="프로젝트 관리 · 편집" title="프로젝트 관리">⋯</button>
          </div>
        </article>
      `;
    };
    const bodyHtml = prefs.view === 'table'
      ? (projs.length ? `
        <div class="pf-table-wrap">
          <table class="pf-table">
            <thead><tr><th></th><th>프로젝트</th><th>상태</th><th>진척률</th><th>할일 (완/중/막)</th><th>오픈 TODO</th><th>확인할 일·지연</th><th>동작</th></tr></thead>
            <tbody>
              ${projs.map(p => {
                const s = p.summary || {};
                const pct = readHubProgress(s, { doneKey: 'task_done', totalKey: 'task_total' }).pct;
                const pinned = prefs.pinned.has(p.project_id);
                const act = getProjectLiveActivity(p);
                const oTodo = openTodosOf(p);
                const projInboxCnt = projInboxCountMap.has(p.project_id) ? projInboxCountMap.get(p.project_id) : (s.inbox_count || 0);
                return `
                  <tr data-proj-row="${esc(p.project_id)}" class="${state.projectId === p.project_id ? 'active-row' : ''}">
                    <td data-label="고정"><button type="button" class="pf-pin-btn ${pinned ? 'pinned' : ''}" data-pin-proj="${esc(p.project_id)}" aria-label="즐겨찾기 토글">${pinned ? '★' : '☆'}</button></td>
                    <td data-label="프로젝트"><div style="display:flex;align-items:center;gap:6px;min-width:0;flex-wrap:wrap"><span style="width:8px;height:8px;border-radius:50%;background:${peerColor(p.project_id).bg};flex-shrink:0"></span>${refHtml({ kind: 'project', id: p.project_id, label: p.name, cls: 'pt-ref-title' })}<span class="mono muted" style="font-size:10.5px">${esc(p.repo)}</span></div></td>
                    <td data-label="상태"><span class="traffic-pill ${act.pillCls}" title="${esc(act.title)}" data-noref="status-label">${act.spinning ? '<span class="pf-spinner" aria-hidden="true"></span>' : `<span class="dot ${act.dotCls}" aria-hidden="true"></span>`}${esc(act.label)}</span></td>
                    <td data-label="진척률" class="num" style="min-width:110px"><div style="display:flex;align-items:center;gap:6px;flex:1;justify-content:flex-end"><b class="mono tabular-nums">${pct}%</b><div style="flex:1;max-width:120px">${sparkBarHtml(s)}</div></div></td>
                    <td data-label="할일 (완/중/막)" class="num mono tabular-nums">${countHtml({ kind: 'task', filter: { project: p.project_id, status: 'done' }, count: s.task_done || 0 })} / ${countHtml({ kind: 'task', filter: { project: p.project_id, status: 'running' }, count: liveRunOfProject(p) })} / ${countHtml({ kind: 'task', filter: { project: p.project_id, status: 'blocked' }, count: s.task_blocked || 0 })}</td>
                    <td data-label="오픈 TODO" class="num mono tabular-nums">${oTodo > 0 ? `<span class="badge cyan" data-noref="todo-count">${oTodo}건</span>` : '<span class="muted" data-noref="zero">0</span>'}</td>
                    <td data-label="확인할 일·지연" class="num mono tabular-nums">${countHtml({ kind: 'decision', filter: { project: p.project_id, view: 'inbox' }, count: projInboxCnt })} · <span data-noref="drift">${s.drift_count || 0}</span></td>
                    <td><button class="btn xs primary" data-open-ws="${esc(p.project_id)}">진입</button></td>
                  </tr>`;
              }).join('')}
            </tbody>
          </table>
        </div>` : emptyHtml)
      : prefs.view === 'workspaces'
        ? (projs.length ? renderWorkspaceMatrixHtml(projs) : emptyHtml)
        : (projs.length ? (() => {
            const focusedProjs = state.projectId ? projs.filter(p => p.project_id === state.projectId) : projs;
            const otherProjs = state.projectId ? projs.filter(p => p.project_id !== state.projectId) : [];
            const primaryList = focusedProjs.length > 0 ? focusedProjs : projs;
            const restList = focusedProjs.length > 0 ? otherProjs : [];
            return `<div class="grid-4 ${primaryList.length === 1 ? 'pf-grid-single' : primaryList.length === 2 ? 'pf-grid-pair' : ''}">
              ${primaryList.map(renderProjCard).join('')}
            </div>
            ${restList.length ? `<details class="pf-other-projects-fold" style="margin-top:12px"><summary style="cursor:pointer;font-size:13px;font-weight:600;padding:8px 4px">다른 프로젝트 ${restList.length}개 보기</summary><div class="grid-4 ${restList.length === 1 ? 'pf-grid-single' : restList.length === 2 ? 'pf-grid-pair' : ''}" style="margin-top:8px">${restList.map(renderProjCard).join('')}</div></details>` : ''}`;
          })() : `<div class="grid-4">${emptyHtml}</div>`);

    const pfSortLabels = { risk: '위험순', pct: '진척순', todos: 'TODO순', active: '활성순', name: '이름순' };
    el.innerHTML = `
      <div class="toolbar pf-toolbar-desktop">
        <div class="toolbar-left">
          <h2 class="sec-title">전체 프로젝트 현황</h2>
        </div>
        <div class="toolbar-right">
          <button class="btn ${baseProjs.length >= 1 && obModel.doneCount >= obModel.total ? 'xs' : 'sm'} ghost" id="btnOpenOnboarding" title="워크스페이스 시작하기 · 온보딩 가이드 열기">${baseProjs.length >= 1 && obModel.doneCount >= obModel.total ? '가이드' : `✦ 시작하기${obModel.doneCount < obModel.total ? ` (${obModel.doneCount}/${obModel.total})` : ''}`}</button>
          <button class="btn primary" id="btnAddProject">+ 새 프로젝트 등록</button>
        </div>
      </div>

      ${obStripHtml}

      ${hmCatchupHtml}

      ${hmStatusHtml}

      ${hmKpiHtml}

      ${hmInboxHtml}

      ${hmPr3GridHtml}

      <div class="pf-filter-bar">
        <div class="pf-pills mob-scroll-strip" role="group" aria-label="포트폴리오 상태 필터">
          <button type="button" class="pf-pill ${prefs.filter === 'all' ? 'active' : ''}" data-pf-filter="all">전체 <span class="cnt">${cntAll}</span></button>
          <button type="button" class="pf-pill ${prefs.filter === 'risk' ? 'active' : ''}" data-pf-filter="risk">위험·차단 <span class="cnt">${cntRisk}</span></button>
          <button type="button" class="pf-pill ${prefs.filter === 'active' ? 'active' : ''}" data-pf-filter="active">진행 중 <span class="cnt">${cntActive}</span></button>
          <button type="button" class="pf-pill ${prefs.filter === 'done' ? 'active' : ''}" data-pf-filter="done">완료·보관 <span class="cnt">${cntDone}</span></button>
          <button type="button" class="pf-pill ${state.includeArchived ? 'active' : ''}" id="btnMobPfArchived" aria-pressed="${state.includeArchived ? 'true' : 'false'}">보관 포함</button>
        </div>
        <div class="pf-controls">
          <button type="button" class="pf-pill mob-only" id="btnMobPfSort" aria-label="포트폴리오 정렬 선택">${pfSortLabels[prefs.sort] || '정렬'} ▾</button>
          <select id="pfSortSel" class="btn sm" aria-label="포트폴리오 정렬">
            <option value="risk" ${prefs.sort === 'risk' ? 'selected' : ''}>정렬: 위험 우선</option>
            <option value="pct" ${prefs.sort === 'pct' ? 'selected' : ''}>정렬: 진척률순</option>
            <option value="todos" ${prefs.sort === 'todos' ? 'selected' : ''}>정렬: 오픈 TODO순</option>
            <option value="active" ${prefs.sort === 'active' ? 'selected' : ''}>정렬: 활성 과제순</option>
            <option value="name" ${prefs.sort === 'name' ? 'selected' : ''}>정렬: 이름 A-Z</option>
          </select>
          <div class="seg-pill" id="pfViewSwitch" role="group" aria-label="포트폴리오 표시 방식 (카드 · 표 · 워크스페이스)">
            <button type="button" data-pf-view="grid" class="${prefs.view === 'grid' ? 'active' : ''}">카드</button>
            <button type="button" data-pf-view="table" class="${prefs.view === 'table' ? 'active' : ''}">표</button>
            <button type="button" data-pf-view="workspaces" class="${prefs.view === 'workspaces' ? 'active' : ''}" title="프로젝트 › 워크스페이스(영역·브랜치) 단위 통합 관제 매트릭스">워크스페이스</button>
          </div>
        </div>
      </div>

      ${bodyHtml}
    `;

    el.querySelector('#chkShowArchived')?.addEventListener('change', async e => {
      await setIncludeArchived(e.target.checked);
    });
    el.querySelector('#btnMobPfArchived')?.addEventListener('click', async () => {
      await setIncludeArchived(!state.includeArchived);
    });
    el.querySelector('#btnMobPfSort')?.addEventListener('click', () => {
      const sortOpts = [
        ['risk', '위험·병목 우선', '차단·커밋 지연·미결정이 많은 프로젝트 먼저'],
        ['pct', '진척률순', '완료율이 높은 프로젝트 먼저'],
        ['todos', '오픈 TODO순', '미완료 TODO 항목이 많은 순'],
        ['active', '활성 과제순', '현재 실행 중인 에이전트가 많은 순'],
        ['name', '이름 A-Z', '프로젝트 이름 알파벳/가나다순']
      ];
      const html = sortOpts.map(([k, lbl, desc]) => `
        <button type="button" class="mob-sheet-row ${prefs.sort === k ? 'active' : ''}" data-mob-pf-sort="${k}">
          <span><b>${lbl}</b><br><small>${desc}</small></span>
          ${prefs.sort === k ? '<span class="badge cyan">선택됨</span>' : ''}
        </button>
      `).join('');
      openMobActionSheet('포트폴리오 정렬', html, '', body => {
        body.querySelectorAll('[data-mob-pf-sort]').forEach(b => b.addEventListener('click', () => {
          try { localStorage.setItem('pt.pf.sort', b.dataset.mobPfSort); } catch {}
          closeMobActionSheet();
          renderPortfolioView(el);
        }));
      });
    });
    el.querySelector('#btnAddProject').addEventListener('click', () => openProjectModal(null));
    el.querySelector('#btnOpenOnboarding')?.addEventListener('click', () => openOnboardingHome());
    el.querySelectorAll('[data-home-jump]').forEach(b => b.addEventListener('click', () => switchTab(b.dataset.homeJump)));
    el.querySelectorAll('[data-jump-stuck-task]').forEach(b => b.addEventListener('click', async e => {
      e.preventDefault();
      const tid = b.dataset.jumpStuckTask;
      if (tid) await openRef({ kind: 'task', id: tid });
      else await openList({ kind: 'task', filter: state.projectId ? { project: state.projectId } : {} });
    }));
    el.querySelectorAll('[data-jump-ms]').forEach(b => b.addEventListener('click', () => {
      navigateToMilestone(b.dataset.jumpMs, b.dataset.jumpMsProj || '');
    }));
    el.querySelector('#btnHmRetryInbox')?.addEventListener('click', async () => {
      await refreshAll();
    });
    el.querySelector('#btnHmToggleMsAll')?.addEventListener('click', () => {
      state.hmShowAllMilestones = !state.hmShowAllMilestones;
      renderPortfolioView(el);
    });
    el.querySelector('#btnHmRetryFlow')?.addEventListener('click', async () => {
      await refreshAll();
    });
    el.querySelector('#btnDismissHmCatchup')?.addEventListener('click', () => {
      try { localStorage.setItem(HOME_LAST_SEEN_KEY, String(Date.now())); } catch {}
      renderPortfolioView(el);
    });
    el.querySelector('#btnHmPairAssign')?.addEventListener('click', () => {
      openQuickAssignModal(hmUnassignedList, hmIdleTarget);
    });
    el.querySelectorAll('[data-hm-jump-task]').forEach(b => b.addEventListener('click', async e => {
      e.preventDefault();
      const tid = b.dataset.hmJumpTask;
      if (tid) await openRef({ kind: 'task', id: tid });
      else await openList({ kind: 'task', filter: state.projectId ? { project: state.projectId } : {} });
    }));
    el.querySelectorAll('[data-hm-working-status]').forEach(btn => btn.addEventListener('click', async ev => {
      ev.stopPropagation();
      const statusKey = btn.dataset.hmWorkingStatus || '';
      const labelMap = { silent: '신호 없음', blocked: '막힘', verify: '검증 기다림', idle: '쉬는 중', working: '일하는 중' };
      const targetLabel = labelMap[statusKey] || '';
      const matched = (homeModel.participants || []).filter(p => p.statusLabel === targetLabel);
      const pid = state.projectId || '';
      if (matched.length === 1) {
        const one = matched[0];
        if (statusKey === 'silent' && one.hostId) {
          await openRef({ kind: 'device', id: one.hostId });
        } else {
          await openRef({ kind: 'person', id: one.refId || one.name });
        }
        return;
      }
      await openList({ kind: 'person', filter: { status: statusKey, ...(pid ? { project: pid } : {}) } });
    }));
    el.querySelectorAll('[data-hm-kpi]').forEach(c => {
      const runKpi = async () => {
        const key = c.dataset.hmKpi;
        const pid = state.projectId || '';
        if (key === 'working') {
          await openList({ kind: 'device', filter: { status: 'working', ...(pid ? { project: pid } : {}) } });
          return;
        }
        if (key === 'late') {
          await openList({ kind: 'milestone', filter: { late: true, ...(pid ? { project: pid } : {}) } });
          return;
        }
        if (key === 'inbox') {
          await openList({ kind: 'decision', filter: { view: 'inbox', ...(pid ? { project: pid } : {}) } });
          return;
        }
        if (key === 'progress') {
          await openList({ kind: 'task', filter: { status: 'done', ...(pid ? { project: pid } : {}) } });
        }
      };
      c.addEventListener('click', runKpi);
      c.addEventListener('keydown', ev => {
        const ime = (typeof isImeComposing === "function") ? isImeComposing(ev) : Boolean(ev && (ev.isComposing || ev.keyCode === 229 || ev.which === 229));
        if (ime) return;
        if (ev.key === 'Enter' || ev.key === ' ') { ev.preventDefault(); runKpi(); }
      });
    });
    bindUnifiedInboxActions(el, { stayOnInbox: false });
    el.querySelector('#btnPfOpenObStrip')?.addEventListener('click', () => openOnboardingHome());
    el.querySelector('#btnPfHideObStrip')?.addEventListener('click', () => {
      try { localStorage.setItem('pt.onboarding.bannerHidden', '1'); } catch {}
      renderPortfolioView(el);
      toast('시작 설정 배너를 숨겼습니다. 하단 "시작하기"에서 언제든 열 수 있습니다.', 'info', {
        label: '되돌리기',
        onClick: () => {
          try { localStorage.removeItem('pt.onboarding.bannerHidden'); } catch {}
          renderPortfolioView(el);
        }
      });
    });
    el.querySelector('#btnPfEmptyNewProj')?.addEventListener('click', () => openProjectModal(null));
    el.querySelector('#btnPfClearFilters')?.addEventListener('click', () => {
      state.pfFilter = 'all';
      state.search = '';
      syncSearchInputUi();
      syncUrlHashState();
      renderPortfolioView(el);
    });
    el.querySelectorAll('[data-pf-filter]').forEach(b => b.addEventListener('click', async () => {
      state.pfFilter = b.dataset.pfFilter;
      syncUrlHashState();
      if (b.dataset.pfFilter === 'done' && !state.includeArchived) {
        await setIncludeArchived(true);
        return;
      }
      renderPortfolioView(el);
    }));
    el.querySelectorAll('[data-kpi-act]').forEach(c => {
      const runKpi = async () => {
        const act = c.dataset.kpiAct;
        // MOB3-R08: 모바일에서는 KPI 원탭 딥링크 → mobNavigateWithReturn (1탭 복귀 필 연동)
        if (isMobileViewport() && act === 'risk') {
          openMobInboxSheet();
          return;
        }
        if (isMobileViewport() && act === 'devices') {
          mobNavigateWithReturn('devices');
          return;
        }
        if (act === 'devices') { switchTab('devices'); return; }
        state.pfFilter = (act !== 'all' && state.pfFilter === act) ? 'all' : act;
        if (act === 'done' && state.pfFilter === 'done' && !state.includeArchived) {
          await setIncludeArchived(true);
          return;
        }
        renderPortfolioView(el);
      };
      c.addEventListener('click', runKpi);
      c.addEventListener('keydown', ev => {
        const ime = (typeof isImeComposing === "function") ? isImeComposing(ev) : Boolean(ev && (ev.isComposing || ev.keyCode === 229 || ev.which === 229));
        if (ime) return;
        if (ev.key === 'Enter' || ev.key === ' ') { ev.preventDefault(); runKpi(); }
      });
    });
    // MOB3-R08: 카드 수치 타일 원탭 딥링크 (완료/실행→할일, PR→진행중, 미결정→논의) + 복귀 필
    el.querySelectorAll('[data-pf-metric]').forEach(b => {
      const runMetric = async () => {
        const m = b.dataset.pfMetric;
        const targetTab = m === 'pr' ? 'inflight' : (m === 'inbox' ? 'threads' : (m === 'run' ? 'wbs' : 'tasks'));
        const pid = b.dataset.pfProj || b.closest('[data-proj-card]')?.dataset.projCard || '';
        const projChanged = Boolean(pid && state.projectId !== pid);
        if (pid) {
          state.projectId = pid;
          state.milestoneId = '';
        }
        if (isMobileViewport()) await mobNavigateWithReturn(targetTab);
        else await switchTab(targetTab);
        if (projChanged || pid) await refreshAll();
      };
      b.addEventListener('click', ev => {
        ev.stopPropagation();
        runMetric();
      });
      b.addEventListener('keydown', ev => {
        const ime = (typeof isImeComposing === "function") ? isImeComposing(ev) : Boolean(ev && (ev.isComposing || ev.keyCode === 229 || ev.which === 229));
        if (ime) return;
        if (ev.key === 'Enter' || ev.key === ' ') { ev.preventDefault(); ev.stopPropagation(); runMetric(); }
      });
    });
    el.querySelectorAll('[data-pf-jump-devices]').forEach(b => b.addEventListener('click', async ev => {
      ev.stopPropagation();
      const pid = b.dataset.pfJumpDevices || '';
      if (pid) {
        state.projectId = pid;
        state.milestoneId = '';
      }
      if (isMobileViewport()) await mobNavigateWithReturn('devices');
      else await switchTab('devices');
      if (pid) await refreshAll();
    }));
    el.querySelector('#pfSortSel')?.addEventListener('change', e => {
      try { localStorage.setItem('pt.pf.sort', e.target.value); } catch {}
      renderPortfolioView(el);
    });
    el.querySelectorAll('#pfViewSwitch button').forEach(b => b.addEventListener('click', () => {
      try { localStorage.setItem('pt.pf.view', b.dataset.pfView); } catch {}
      renderPortfolioView(el);
    }));
    el.querySelectorAll('[data-pin-proj]').forEach(b => b.addEventListener('click', e => {
      e.stopPropagation();
      toggleProjectPin(b.dataset.pinProj);
    }));
    el.querySelectorAll('[data-toggle-todo], [data-toggle-todo-foot]').forEach(b => b.addEventListener('click', e => {
      e.stopPropagation();
      const pid = b.dataset.toggleTodo || b.dataset.toggleTodoFoot;
      if (state.pfExpandedTodos.has(pid)) state.pfExpandedTodos.delete(pid);
      else state.pfExpandedTodos.add(pid);
      renderPortfolioView(el);
    }));
    el.querySelectorAll('[data-proj-card], [data-proj-row]').forEach(c => c.addEventListener('click', e => {
      if (e.target.closest('button, a')) return;
      const pid = c.dataset.projCard || c.dataset.projRow;
      if (pid) { e.preventDefault(); openRef({ kind: 'project', id: pid }); }
    }));
    if (!window._ptPfLiveTick) {
      window._ptPfLiveTick = setInterval(() => {
        if (state.tab !== 'portfolio' || document.hidden) return;
        const mainEl = document.getElementById('mainView');
        if (!mainEl || !mainEl.querySelector('.pf-spinner')) return;
        if (typeof userHoldsUi === 'function' && userHoldsUi()) return;
        if (typeof hasUnsavedReplyDraft === 'function' && hasUnsavedReplyDraft()) return;
        if (document.activeElement && mainEl.contains(document.activeElement)) return;
        if (typeof isAnyModalOrOverlayOpen === 'function' && isAnyModalOrOverlayOpen()) return;
        renderMainView();
      }, 30000);
    }
    el.querySelectorAll('[data-open-ws]').forEach(b => b.addEventListener('click', async e => {
      e.stopPropagation();
      state.projectId = b.dataset.openWs;
      state.milestoneId = '';
      await switchTab('wbs');
      await refreshAll();
    }));
    el.querySelectorAll('[data-edit-proj]').forEach(b => b.addEventListener('click', e => {
      e.stopPropagation();
      const p = state.projects.find(x => x.project_id === b.dataset.editProj);
      if (p) openProjectModal(p);
    }));
    // ---- BB-11: 워크스페이스 매트릭스 상호작용 (열기 · PR 상세 · 1클릭 재전송/이어하기) ----
    el.querySelectorAll('[data-ws-open-area]').forEach(b => b.addEventListener('click', e => {
      e.preventDefault();
      e.stopPropagation();
      const aid = b.dataset.wsOpenArea;
      const a = (state.areas || []).find(x => x.area_id === aid);
      if (a) openRef({ kind: 'area', id: a.area_id });
      else toast('해당 영역 정보를 찾을 수 없습니다.', 'err');
    }));
    el.querySelectorAll('[data-ws-pr]').forEach(b => b.addEventListener('click', e => {
      e.preventDefault();
      e.stopPropagation();
      const area = (state.areas || []).find(x => x.area_id === b.dataset.wsPr);
      const items = area ? wsInflightItemsForArea(area) : [];
      const item = items.find(it => it && it.pr_number) || items[0] || null;
      if (item) openRef({ kind: 'pr', id: String(item.id || item.pr_number) });
      else openList({ kind: 'pr', filter: state.projectId ? { project: state.projectId } : {} });
    }));
    el.querySelectorAll('[data-ws-retry]').forEach(b => b.addEventListener('click', async e => {
      e.stopPropagation();
      const retryKey = b.dataset.idemKey || (b.dataset.idemKey = makeIdempotencyKey());
      await runWithSubmitGuard(b, async () => {
        await wsRetryTask(b.dataset.wsRetry, retryKey);
        delete b.dataset.idemKey;
      }, { busyLabel: '재전송 중…' });
    }));
    // DA100-W4 (#97): Mobile home recent agent activity feed when few projects exist
    if (projs.length <= 2 && prefs.view === 'grid') {
      const recentTasks = [...(state.tasks || [])]
        .sort((a, b) => Number(b.updated_at || 0) - Number(a.updated_at || 0))
        .slice(0, 3);
      if (recentTasks.length) {
        const sec = document.createElement('section');
        sec.className = 'w4-mob-recent-feed';
        sec.setAttribute('aria-label', '최근 에이전트 활동');
        sec.innerHTML = `<h3>최근 에이전트 활동</h3>${recentTasks.map(t => `<button type="button" class="w4-mob-recent-row" data-w4-recent-task="${esc(t.task_id)}"><span style="min-width:0;overflow:hidden;text-overflow:ellipsis;white-space:nowrap">${esc(t.title || '이름 없는 할일')}</span><small>${esc(taskStatusKo(t.status))}</small></button>`).join('')}`;
        sec.querySelectorAll('[data-w4-recent-task]').forEach(btn => btn.addEventListener('click', e => {
          e.preventDefault();
          const tid = btn.dataset.w4RecentTask;
          if (tid) openRef({ kind: 'task', id: tid });
        }));
        el.appendChild(sec);
      }
    }
  }

  function openProjectInspector(p) {
    const s = p.summary || {};
    const { done: pDone, total: pTotal, pct } = readHubProgress(s, { doneKey: 'task_done', totalKey: 'task_total' });
    const deployUrl = typeof safeHttpUrl === 'function' ? safeHttpUrl(p.deploy_url || '') : '';
    const deployHtml = deployUrl
      ? `<a href="${esc(deployUrl)}" target="_blank" rel="noopener noreferrer">${esc(deployUrl)}</a>`
      : '<span class="muted">미등록</span>';
    const participantsLoaded = Array.isArray(state.projectParticipants) && state.projectParticipants.length > 0;
    const memberCount = participantsLoaded
      ? state.projectParticipants.filter(m => m.project_id === p.project_id).length
      : (s.member_count ?? '-');
    const projectAreas = (state.areas || []).filter(a => a.project_id === p.project_id);
    const projectAreaIds = new Set(projectAreas.map(a => a.area_id));
    const projectTasks = (state.tasks || []).filter(t => t.project_id === p.project_id);
    const openPrRank = (it, secKey) => {
      const ci = String(it.ci_status || '').trim().toLowerCase();
      const ms = String(it.mergeable_state || '').trim().toLowerCase();
      if (secKey === 'merge_queue' || ((ci === 'passing' || ci === 'success') && ms === 'clean')) return 0;
      if (secKey === 'ready_review' || secKey === 'to_approve') return 1;
      if (it.need_you && ci !== 'failing') return 2;
      if (secKey === 'shipping') return 3;
      if (secKey === 'verifying') return 4;
      if (secKey === 'coding') return 5;
      return 6;
    };
    const openPrTone = (it, secKey) => {
      const ci = String(it.ci_status || '').trim().toLowerCase();
      if (ci === 'failing' || secKey === 'failing') return { cls: 'danger', txt: 'CI 실패' };
      if (secKey === 'merge_queue' || ((ci === 'passing' || ci === 'success') && String(it.mergeable_state || '').toLowerCase() === 'clean')) return { cls: 'ok', txt: '병합 가능' };
      if (it.need_you) return { cls: 'warn', txt: '결단 대기' };
      if (secKey === 'ready_review' || secKey === 'to_approve') return { cls: 'indigo', txt: '리뷰 대기' };
      if (secKey === 'shipping') return { cls: 'cyan', txt: '배포 중' };
      if (secKey === 'verifying') return { cls: 'warn', txt: '검증 중' };
      return { cls: '', txt: '작성 중' };
    };
    const openPrItems = [];
    const seenPr = new Set();
    ((state.inflight && Array.isArray(state.inflight.sections)) ? state.inflight.sections : []).forEach(sec => {
      const secKey = String(sec.key || '');
      if (secKey === 'landed' || secKey === 'shipped') return;
      (Array.isArray(sec.items) ? sec.items : []).forEach(it => {
        if (!it || it.status === 'merged' || it.section === 'landed' || it.section === 'shipped') return;
        const matchProj = it.project_id
          ? it.project_id === p.project_id
          : (state.projectId === p.project_id || (it.area_id && projectAreaIds.has(it.area_id)));
        if (!matchProj) return;
        const key = it.pr_number ? `pr:${it.pr_number}` : `id:${it.id || it.task_id}`;
        if (!key || seenPr.has(key)) return;
        seenPr.add(key);
        openPrItems.push({ it, secKey, rank: openPrRank(it, secKey) });
      });
    });
    openPrItems.sort((a, b) => a.rank - b.rank || Number(Boolean(b.it.need_you)) - Number(Boolean(a.it.need_you)) || Number(b.it.pr_number || 0) - Number(a.it.pr_number || 0));
    const inflightLoaded = Boolean(state.inflight && Array.isArray(state.inflight.sections));
    const openPrCount = inflightLoaded ? openPrItems.length : Number(s.open_pr_count || 0);
    const projInboxCount = (() => {
      const pm = buildCurrentHomeModel(Date.now(), p.project_id);
      return pm && pm.kpiMap && pm.kpiMap.inboxCount !== null ? pm.kpiMap.inboxCount : pm.inboxItems.length;
    })();
    const areasLoadedForProject = projectAreas.length > 0
      || (Number(s.area_count || 0) === 0 && (!state.projectId || state.projectId === p.project_id));
    const projDriftDisplay = areasLoadedForProject
      ? projectAreas.filter(isAreaCommitLate).length
      : Number(s.drift_count || 0);
    const topPrs = openPrItems.slice(0, 5);
    const prListHtml = topPrs.length
      ? `<div class="insp-ref-list">${topPrs.map(({ it, secKey }) => {
          const tone = openPrTone(it, secKey);
          const prId = String(it.id || it.task_id || it.pr_number || '');
          const prLabel = it.pr_number ? `#${it.pr_number} · ${it.title || 'PR'}` : (it.title || prId);
          return `<div class="insp-ref-row">
            <div class="insp-ref-row-main"><button type="button" class="insp-ref-row-title" data-ref="${esc(`pr:${prId}`)}" data-insp-proj-pr="${esc(prId)}" title="${esc(prLabel)} 열기">${esc(prLabel)}</button></div>
            <div class="insp-ref-row-meta"><span class="badge ${tone.cls}">${esc(tone.txt)}</span></div>
          </div>`;
        }).join('')}</div>`
      : '<div class="muted" style="font-size:12px">열린 PR이 없습니다.</div>';
    const areaListHtml = projectAreas.length
      ? `<div class="insp-ref-list">${projectAreas.map(a => {
          const areaTasks = projectTasks.filter(t => t.area_id === a.area_id && t.status !== 'cancelled');
          const activeCnt = areaTasks.filter(t => !isTaskProgressDoneStatus(t.status)).length;
          const approved = Boolean(a.approved_by);
          const driftCnt = Number(a.drift_count || 0);
          const isLate = isAreaCommitLate(a);
          return `<div class="insp-ref-row">
            <div class="insp-ref-row-main"><button type="button" class="insp-ref-row-title" data-ref="${esc(`area:${a.area_id}`)}" data-insp-proj-area="${esc(a.area_id)}" title="${esc(a.name || a.area_id)} 영역 열기">${esc(a.name || a.area_name || a.area_id)}</button></div>
            <div class="insp-ref-row-meta">
              <span class="badge">남은 할일 ${activeCnt}건</span>
              ${isLate ? `<span class="badge danger">${driftCnt > 0 ? `늦음 ${driftCnt}` : '늦음'}</span>` : ''}
              <span class="badge ${approved ? 'ok' : 'warn'}">${approved ? '승인' : '미승인'}</span>
            </div>
          </div>`;
        }).join('')}</div>`
      : '<div class="muted" style="font-size:12px">등록된 영역이 없습니다.</div>';
    setInspector('프로젝트 요약', `${p.name} (${p.project_id})`, `
      <div class="insp-sec">
        <h4>프로젝트 속성</h4>
        <div class="cir-prop-list">
          <div class="cir-prop-row"><div class="cir-prop-k">상태</div><div class="cir-prop-v">${statusBadge(p.status)}</div></div>
          <div class="cir-prop-row"><div class="cir-prop-k">진척도</div><div class="cir-prop-v"><button type="button" class="pt-ref-inline" data-list="task" data-filter="${esc(encodeRefFilter({ project: p.project_id, status: 'done' }))}" title="끝난 할일 보기">${cirCapacityRingHtml(pct)} <b>${pct}%</b> <span>(${pDone}/${pTotal})</span></button></div></div>
          <div class="cir-prop-row"><div class="cir-prop-k">배포 URL</div><div class="cir-prop-v">${deployHtml}</div></div>
          <div class="cir-prop-row"><div class="cir-prop-k">저장소</div><div class="cir-prop-v">${esc(p.repo || '-')} · ${esc(p.default_branch || 'main')}</div></div>
          <div class="cir-prop-row"><div class="cir-prop-k">참여 팀원</div><div class="cir-prop-v"><b>${esc(String(memberCount))}</b>명</div></div>
        </div>
        <div class="mini-4" style="grid-template-columns:repeat(3,1fr);margin-top:6px">
          ${openPrCount > 0
            ? `<button type="button" class="mini-cell" data-list="pr" data-filter="${esc(encodeRefFilter({ project: p.project_id }))}" title="열린 PR 보기"><b class="tabular-nums">${openPrCount}</b><span>열린 PR</span></button>`
            : `<div class="mini-cell is-zero" aria-disabled="true" data-noref="zero"><b class="tabular-nums">0</b><span>열린 PR</span></div>`}
          ${projInboxCount > 0
            ? `<button type="button" class="mini-cell" data-list="decision" data-filter="${esc(encodeRefFilter({ project: p.project_id, view: 'inbox' }))}" title="확인할 일 보기"><b class="tabular-nums">${projInboxCount}</b><span>확인할 일</span></button>`
            : `<div class="mini-cell is-zero" aria-disabled="true" data-noref="zero"><b class="tabular-nums">0</b><span>확인할 일</span></div>`}
          ${projDriftDisplay > 0
            ? `<button type="button" class="mini-cell" data-list="area" data-filter="${esc(encodeRefFilter({ project: p.project_id, status: 'drift' }))}" title="커밋 늦은 영역 보기"><b class="tabular-nums">${projDriftDisplay}</b><span>커밋 늦음</span></button>`
            : `<div class="mini-cell is-zero" aria-disabled="true" data-noref="zero"><b class="tabular-nums">0</b><span>커밋 늦음</span></div>`}
        </div>
        <div style="display:flex;gap:6px;margin-top:4px">
          <button class="btn sm primary" id="btnInspEnterWs" style="flex:1">작업 현황 보기 (WBS)</button>
          <button class="btn sm" id="btnInspEditProj">기본정보 수정</button>
        </div>
      </div>
      <div class="insp-sec">
        <div class="insp-sec-head">
          <h4>열린 PR ${openPrItems.length}</h4>
          <div class="insp-sec-acts">
            <button type="button" class="btn xs ghost" id="btnInspProjSyncGh">↻ GitHub 동기화</button>
            <button type="button" class="btn xs" data-list="pr" data-filter="project=${esc(p.project_id)}">PR 모두 보기</button>
          </div>
        </div>
        ${prListHtml}
      </div>
      <div class="insp-sec">
        <div class="insp-sec-head">
          <h4>영역 ${projectAreas.length}</h4>
          <div class="insp-sec-acts">
            <button type="button" class="btn xs ghost" id="btnInspProjAddArea">+ 영역 추가</button>
            <button type="button" class="btn xs" data-list="area" data-filter="project=${esc(p.project_id)}">영역 모두 보기</button>
          </div>
        </div>
        ${areaListHtml}
      </div>
      <div class="insp-sec">
        <h4>체크리스트</h4>
        <div style="display:flex;gap:6px;flex-wrap:wrap">
          ${p.ci_ready ? '<span class="badge ok">✓ CI 연결됨</span>' : ''}
          ${p.ruleset_ready ? '<span class="badge ok">✓ Branch Ruleset</span>' : ''}
          <span class="badge">커밋 늦음 경고 ${p.drift_warn_n ?? 20}커밋</span>
        </div>
      </div>
    `, { type: 'project', id: p.project_id, title: p.name, data: p });

    document.getElementById('btnInspEnterWs').addEventListener('click', async () => {
      state.projectId = p.project_id;
      state.milestoneId = '';
      await switchTab('wbs');
      await refreshAll();
    });
    document.getElementById('btnInspEditProj').addEventListener('click', () => openProjectModal(p));
    document.getElementById('btnInspProjSyncGh')?.addEventListener('click', async e => {
      const btn = e.currentTarget;
      const syncKey = btn.dataset.idemKey || (btn.dataset.idemKey = makeIdempotencyKey());
      await runWithSubmitGuard(btn, async () => {
        try {
          const r = await api(`/api/projects/${encodeURIComponent(p.project_id)}/sync-github`, {
            method: 'POST',
            headers: idempotencyHeaders(syncKey),
            body: '{}'
          });
          delete btn.dataset.idemKey;
          const errCount = Array.isArray(r?.errors) ? r.errors.length : 0;
          const syncErr = r?.sync_error ? String(r.sync_error).trim() : '';
          if (r?.ok === false || syncErr) {
            toast(`GitHub 동기화 실패: ${syncErr || (errCount > 0 ? `오류 ${errCount}건` : '알 수 없는 오류')}`, 'err');
          } else {
            toast(`GitHub 동기화 완료 (${r?.synced_areas || 0}개 영역)`, 'ok');
          }
          await refreshAll();
          const refreshed = (state.projects || []).find(x => x.project_id === p.project_id);
          if (refreshed && state.selected?.type === 'project' && state.selected?.id === p.project_id) {
            openProjectInspector(refreshed);
          }
        } catch (err) {
          toast(err.message, 'err');
        }
      }, { busyLabel: '동기화 중…' });
    });
    document.getElementById('btnInspProjAddArea')?.addEventListener('click', () => {
      if (state.projectId !== p.project_id) state.projectId = p.project_id;
      openAddAreaModal();
    });
    document.querySelectorAll('[data-insp-proj-pr]').forEach(btn => btn.addEventListener('click', async () => {
      state.projectId = p.project_id;
      await openRef({ kind: 'pr', id: btn.dataset.inspProjPr });
    }));
    document.querySelectorAll('[data-insp-proj-area]').forEach(btn => btn.addEventListener('click', async () => {
      state.projectId = p.project_id;
      await openRef({ kind: 'area', id: btn.dataset.inspProjArea });
    }));
    if (state.tab === 'portfolio' && !state._autoSelecting) {
      const mv = document.getElementById('mainView');
      if (mv) renderPortfolioView(mv);
    }
  }
