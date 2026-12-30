
  // =========================================================
  // UXI-R08 (#60): 프로젝트 참여자 · 담당 현황 로스터
  // =========================================================
  function projectNameById(pid) {
    const p = (state.projects || []).find(x => x.project_id === pid);
    return p ? (p.name || p.project_id) : (pid || '전체 프로젝트');
  }

  function projectParticipantList() {
    return Array.isArray(state.projectParticipants) ? state.projectParticipants : [];
  }

  function projectParticipantPeerIds() {
    return new Set(projectParticipantList().map(p => String(p.peer_id || '')).filter(Boolean));
  }

  function deviceInCurrentProject(d) {
    if (!state.projectId) return true;
    if (d && d.in_project === true) return true;
    return projectParticipantList().some(p => String(p.host_id || '') === String(d.host_id || ''));
  }

  function memberInCurrentProject(peerId) {
    if (!state.projectId) return true;
    return projectParticipantPeerIds().has(String(peerId || ''));
  }

  function deviceProjectBadgeHtml(d) {
    if (!state.projectId) return '';
    const inProj = deviceInCurrentProject(d);
    return `<span class="badge ${inProj ? 'ok' : ''} uxi-proj-flag">${inProj ? '프로젝트 참여' : '다른 프로젝트'}</span>`;
  }

  function rosterRoleText(p) {
    const explicit = String(p.project_role || '').trim();
    if (explicit) return explicit;
    const base = String(p.role || '').trim();
    return base ? humanRoleLabel(base) : '참여자';
  }

  function rosterHostStatusHtml(p) {
    const mp = resolveMemberHostPresence(p);
    if (mp.presence === 'revoked') return '<span class="badge danger" data-noref="status">해지됨</span>';
    if (mp.presence === 'online') return '<span class="badge ok" data-noref="status">켜짐</span>';
    if (mp.presence === 'slow') return '<span class="badge warn" data-noref="status">신호 느림</span>';
    if (mp.presence === 'silent') {
      return `<span class="badge warn" data-noref="status">${esc(mp.silentMinutes !== null ? `${mp.silentMinutes}분째 신호 없음` : '신호 없음')}</span>`;
    }
    return '<span class="badge warn" data-noref="status">신호 없음</span>';
  }

  function rosterAreasHtml(p) {
    const areas = Array.isArray(p.owned_areas) ? p.owned_areas : [];
    if (!areas.length) return '';
    return areas.slice(0, 4).map(a => `
      <button type="button" class="uxi-roster-chip" data-roster-area="${esc(a.area_id || '')}" data-ref="area:${esc(a.area_id || '')}" title="영역 상세 보기">
        ${esc(a.name || '영역')}<span class="uxi-roster-chip-chev" aria-hidden="true">›</span>
      </button>`).join('') + (areas.length > 4 ? `<span class="badge tabular-nums">+${areas.length - 4}</span>` : '');
  }

  function rosterTasksHtml(p) {
    const tasks = Array.isArray(p.active_tasks) ? p.active_tasks : [];
    if (!tasks.length) return '';
    return tasks.slice(0, 3).map(t => `
      <button type="button" class="uxi-roster-chip task" data-roster-task="${esc(t.task_id || '')}" data-ref="task:${esc(t.task_id || '')}" title="할일 상세 보기">
        <span class="uxi-roster-chip-title">${esc(truncText(t.title || '할일', 28))}</span><span class="uxi-roster-chip-chev" aria-hidden="true">›</span>
      </button>`).join('') + (tasks.length > 3 ? `<span class="badge tabular-nums">+${tasks.length - 3}</span>` : '');
  }

  function renderProjectRosterHtml(mobDevPane) {
    const participants = projectParticipantList();
    const scoped = Boolean(state.projectId);
    const hiddenOnMobile = !scoped && mobDevPane !== 'roster';
    const title = scoped ? `${projectNameById(state.projectId)} 에이전트` : '전체 에이전트';
    const sub = scoped
      ? '이 프로젝트에 참여 중인 에이전트입니다.'
      : '전체 프로젝트에서 활동 중인 에이전트입니다.';
    const cards = participants.map(p => {
      const peer = String(p.peer_id || '');
      const pCol = peerColor(peer);
      const hostName = p.host_name || '컴퓨터';
      const areas = Array.isArray(p.owned_areas) ? p.owned_areas : [];
      const activeTasks = Array.isArray(p.active_tasks) ? p.active_tasks : [];
      const activeCnt = Number(p.active_task_count || activeTasks.length || 0);
      const explicit = p.source === 'explicit';
      const cleanName = (p.display_name && !/^mcp-/i.test(p.display_name)) ? p.display_name : rosterRoleText(p);
      return `
        <article class="uxi-member-card" data-roster-peer="${esc(peer)}">
          <div class="uxi-member-head">
            <span class="uxi-member-avatar" style="background:${pCol.bg}" aria-hidden="true">${esc(peerInitials(cleanName || peer))}</span>
            <div class="uxi-member-idbox">
              <button type="button" class="insp-ref-row-title" data-ref="person:${esc(peer)}" style="font-weight:700">${esc(cleanName)}</button>
              <span class="muted">${esc(rosterRoleText(p))} · ${esc(hostName)}</span>
            </div>
            <div class="uxi-member-statuses">
              ${rosterHostStatusHtml(p)}
              ${scoped ? `
                <details class="w2-member-menu">
                  <summary title="에이전트 관리" aria-label="${esc(cleanName)} 관리 메뉴">⋯</summary>
                  <div class="w2-member-menu-pop" role="menu" onclick="event.stopPropagation()">
                    <button type="button" class="btn xs ghost" role="menuitem" data-roster-edit="${esc(peer)}">역할·영역 수정</button>
                    ${explicit ? `<button type="button" class="btn xs danger-outline" role="menuitem" data-roster-delete="${esc(peer)}">프로젝트에서 제외</button>` : ''}
                  </div>
                </details>` : ''}
            </div>
          </div>
          ${areas.length ? `
          <div class="uxi-roster-block">
            <div class="uxi-roster-block-head"><span>담당 영역</span><b class="tabular-nums">${areas.length}</b></div>
            <div class="uxi-roster-chip-row">${rosterAreasHtml(p)}</div>
          </div>` : ''}
          ${activeCnt > 0 ? `
          <div class="uxi-roster-block">
            <div class="uxi-roster-block-head"><span>하는 중 할일</span><b class="tabular-nums">${activeCnt}</b></div>
            <div class="uxi-roster-chip-row">${rosterTasksHtml(p)}</div>
          </div>` : ''}
        </article>`;
    }).join('');
    return `
      <section class="uxi-proj-roster uxi-roster-sec" data-mob-hidden="${hiddenOnMobile ? '1' : '0'}" aria-label="에이전트 현황">
        <div class="uxi-roster-head">
          <div class="uxi-roster-titlebox">
            <h2 class="sec-title">${esc(title)} <span class="badge cyan tabular-nums">${participants.length}명</span></h2>
            <p>${esc(sub)}</p>
          </div>
          <button type="button" class="btn sm primary" id="btnAssignProjMember" data-uxi-assign-member="1" style="min-height:44px">+ 참여자 배정</button>
        </div>
        ${participants.length ? `<div class="uxi-member-grid">${cards}</div>` : `
          <div class="uxi-roster-emptybox">
            <b>아직 참여 중인 에이전트가 없습니다.</b>
            <span>참여자를 배정하거나 에이전트가 할일을 시작하면 이곳에 나타납니다.</span>
          </div>`}
      </section>`;
  }

  function collectDeviceMemberDirectory() {
    const byPeer = new Map();
    (state.devices || []).forEach(d => {
      (d.members || []).forEach(m => {
        const peer = String(m.peer_id || '').trim();
        if (!peer) return;
        byPeer.set(peer, {
          peer_id: peer,
          display_name: m.display_name || peer,
          host_id: d.host_id || m.host_id || '',
          host_name: d.display_name || d.host_id || '',
          agent_id: m.agent_id || '',
          role: m.role || ''
        });
      });
    });
    return [...byPeer.values()].sort((a, b) => String(a.display_name || a.peer_id).localeCompare(String(b.display_name || b.peer_id), 'ko'));
  }

  function renderPmAreaChecklistHtml(pid, areas, selectedIds) {
    const selected = new Set(selectedIds || []);
    const rows = (areas || []).filter(a => !pid || a.project_id === pid || state.projectId === pid);
    if (!rows.length) return '<div class="uxi-pm-empty">이 프로젝트에 아직 영역이 없습니다. 나중에 다시 배정할 수 있습니다.</div>';
    return rows.map(a => `
      <label class="uxi-pm-area-row">
        <input type="checkbox" name="pmOwnedArea" value="${esc(a.area_id)}" ${selected.has(a.area_id) ? 'checked' : ''}>
        <span><b>${esc(a.name || a.area_id)}</b><small>${esc(a.branch || a.area_id)}</small></span>
      </label>`).join('');
  }

  function openProjectMemberModal(existing = null) {
    const projects = state.projects || [];
    if (!projects.length) { toast('먼저 프로젝트를 등록해 주세요.', 'err'); return; }
    const directory = collectDeviceMemberDirectory();
    if (!directory.length) { toast('배정할 연결된 에이전트가 없습니다. 먼저 장치·에이전트를 연결해 주세요.', 'err'); return; }
    const existingPeer = String(existing?.peer_id || '');
    const participantPeers = new Set(projectParticipantList().map(p => String(p.peer_id || '')));
    const defaultProject = state.projectId || (existing && Array.isArray(existing.project_ids) ? existing.project_ids[0] : '') || projects[0].project_id;
    const currentRole = String(existing?.project_role || '').trim();
    const baseRoles = ['리드', '코더', '검증자', '리뷰어', '참여자'];
    const roleOptions = currentRole && !baseRoles.includes(currentRole) ? [currentRole, ...baseRoles] : baseRoles;
    const initialAreas = (existing?.owned_areas || []).map(a => a.area_id).filter(Boolean);
    const selectablePeers = existingPeer
      ? directory.filter(m => m.peer_id === existingPeer)
      : [...directory].sort((a, b) => Number(participantPeers.has(a.peer_id)) - Number(participantPeers.has(b.peer_id)));
    if (!selectablePeers.length) selectablePeers.push(...directory);
    openModal(existingPeer ? `참여자 배정 수정 · ${existingPeer}` : '프로젝트 참여자 배정', `
      <div class="uxi-pm-grid">
        <div class="f-group">
          <label class="f-label" for="pmProject">프로젝트</label>
          <select id="pmProject" ${existingPeer && state.projectId ? 'disabled' : ''}>
            ${projects.map(pr => `<option value="${esc(pr.project_id)}" ${pr.project_id === defaultProject ? 'selected' : ''}>${esc(pr.name || pr.project_id)}</option>`).join('')}
          </select>
          ${existingPeer && state.projectId ? `<input type="hidden" id="pmProjectFixed" value="${esc(state.projectId)}">` : ''}
        </div>
        <div class="f-group">
          <label class="f-label" for="pmPeer">참여자 (연결된 에이전트)</label>
          <select id="pmPeer" ${existingPeer ? 'disabled' : ''}>
            ${selectablePeers.map(m => `<option value="${esc(m.peer_id)}" ${m.peer_id === existingPeer ? 'selected' : ''}>${esc(m.display_name)} · ${esc(m.peer_id)} (${esc(m.host_name || m.host_id)})</option>`).join('')}
          </select>
          ${existingPeer ? `<input type="hidden" id="pmPeerFixed" value="${esc(existingPeer)}">` : ''}
        </div>
        <div class="f-group">
          <label class="f-label" for="pmRole">프로젝트 역할</label>
          <select id="pmRole">
            ${roleOptions.map(r => `<option value="${esc(r)}" ${r === (currentRole || '참여자') ? 'selected' : ''}>${esc(r)}</option>`).join('')}
          </select>
        </div>
        <div class="f-group full">
          <label class="f-label" for="pmNotes">메모 (선택)</label>
          <textarea id="pmNotes" rows="2" maxlength="2000" placeholder="예: 프론트엔드 UI와 커밋 지연 표시를 담당합니다.">${esc(existing?.notes || '')}</textarea>
        </div>
        <div class="f-group full">
          <span class="f-label">담당 영역 (선택)</span>
          <div class="uxi-pm-area-list" id="pmAreaList">${renderPmAreaChecklistHtml(defaultProject, state.areas || [], initialAreas)}</div>
        </div>
        <div class="uxi-pm-help">저장하면 이 프로젝트의 명시적 참여자로 등록됩니다.</div>
      </div>
    `, async () => {
      const pid = (document.getElementById('pmProjectFixed')?.value || document.getElementById('pmProject')?.value || '').trim();
      const peer = (document.getElementById('pmPeerFixed')?.value || document.getElementById('pmPeer')?.value || '').trim();
      const role = (document.getElementById('pmRole')?.value || '참여자').trim();
      const notes = (document.getElementById('pmNotes')?.value || '').trim();
      if (!pid) throw new Error('프로젝트를 선택해 주세요.');
      if (!peer) throw new Error('참여자를 선택해 주세요.');
      const owned = [...document.querySelectorAll('#pmAreaList input[name="pmOwnedArea"]:checked')].map(x => x.value);
      await api(`/api/projects/${encodeURIComponent(pid)}/members`, {
        method: 'POST',
        body: JSON.stringify({ peer_id: peer, project_role: role, owned_area_ids: owned, notes })
      });
      closeModal();
      toast(`${peer} 참여자 배정을 저장했습니다.`, 'ok');
      await refreshAll();
    }, false, null, { wide: true });

    document.getElementById('pmProject')?.addEventListener('change', async e => {
      const pid = e.target.value;
      const box = document.getElementById('pmAreaList');
      if (!box) return;
      box.innerHTML = '<div class="uxi-pm-empty">영역 목록을 불러오는 중...</div>';
      try {
        const r = await api(`/api/areas${qs({ project_id: pid })}`);
        box.innerHTML = renderPmAreaChecklistHtml(pid, r.areas || [], []);
      } catch {
        box.innerHTML = '<div class="uxi-pm-empty">영역 목록을 불러오지 못했습니다. 저장은 계속할 수 있습니다.</div>';
      }
    });
  }

  async function removeProjectMember(peerId) {
    if (!state.projectId) {
      toast('프로젝트를 먼저 선택한 뒤 제외할 수 있습니다.', 'err');
      return;
    }
    const projName = projectNameById(state.projectId);
    openModal('참여자 제외 확인', `
      <div class="w4-alert-danger-box" role="alertdialog" aria-label="참여자 제외 확인">
        <b>${esc(peerId)}</b> 참여자를 <b>${esc(projName)}</b> 프로젝트에서 제외하시겠습니까?<br>
        <span class="muted" style="font-size:12px">기존 작업 이력은 유지되며, 이후 배정 목록에서만 제외됩니다.</span>
      </div>
    `, async () => {
      await api(`/api/projects/${encodeURIComponent(state.projectId)}/members/${encodeURIComponent(peerId)}`, { method: 'DELETE' });
      closeModal();
      toast(`${peerId} 참여자를 프로젝트에서 제외했습니다.`, 'ok');
      await refreshAll();
    });
    const subBtn = document.getElementById('btnSubmitModal');
    if (subBtn) { subBtn.textContent = '제외하기'; subBtn.classList.remove('primary'); subBtn.classList.add('danger'); }
  }

  // =========================================================
  // TEAM-03: 초대된 팀원 (invited people) — 1회용 초대 링크 · 프로젝트 접근 · 내보내기
  // =========================================================
  function invitedPeopleList() {
    return Array.isArray(state.people) ? state.people : [];
  }

  async function refreshPeopleData() {
    try {
      const r = await api('/api/people');
      state.people = Array.isArray(r.people) ? r.people : [];
      state.peopleSignInEnabled = Boolean(r.sign_in_enabled);
      state.peoplePublicUrl = String(r.public_url || '');
      state.peoplePublicUrlConfigured = Boolean(r.public_url_configured);
      state.peopleIsLoopbackUrl = Boolean(r.is_loopback_url);
      state.peopleUrlWarning = String(r.warning || '');
    } catch { /* owner 전용 등 실패 시 기존 데이터 유지 */ }
  }

  function rememberJoinUrl(label, url, expiresAt) {
    state._lastJoinUrl = { label: String(label || '팀원'), url: String(url || ''), expiresAt: Number(expiresAt || 0) };
  }

  function personElapsedText(ms) {
    if (typeof formatElapsedKo === 'function') return formatElapsedKo(ms, 'ms');
    const mins = Math.floor(Math.max(0, Number(ms) || 0) / 60000);
    if (mins < 1) return '방금';
    if (mins < 60) return `${mins}분`;
    const hrs = Math.floor(mins / 60);
    if (hrs < 24) return `${hrs}시간`;
    return `${Math.floor(hrs / 24)}일`;
  }

  function personUnifiedStatusBadgeHtml(p, nowTs = Date.now()) {
    if (String(p && p.status || '') === 'removed') {
      return '<span class="badge danger" data-noref="status">내보냄</span>';
    }
    const inv = p && p.invite && typeof p.invite === 'object' ? p.invite : null;
    const invStatus = String(inv && inv.status || '');
    const devs = Array.isArray(p && p.devices) ? p.devices.filter(d => !isDeviceRevoked(d)) : [];

    if (invStatus === 'pending') {
      const expMs = Number(inv && inv.expires_at || 0);
      if (Number.isFinite(expMs) && expMs > nowTs) {
        const rem = personElapsedText(expMs - nowTs);
        const remLabel = rem === '방금' ? '곧 만료' : `${rem} 남음`;
        return `<span class="badge warn tabular-nums" data-noref="status">아직 안 들어옴 · ${esc(remLabel)}</span>`;
      }
      return '<span class="badge warn" data-noref="status">아직 안 들어옴</span>';
    }
    if (invStatus === 'expired') {
      return '<span class="badge" data-noref="status">초대 만료됨</span>';
    }
    if (invStatus === 'revoked') {
      return '<span class="badge danger" data-noref="status">초대 취소됨</span>';
    }
    if (invStatus === 'used' || devs.length > 0) {
      let latestTs = 0;
      const usedAt = Number(inv && inv.used_at || 0);
      if (Number.isFinite(usedAt) && usedAt > latestTs) latestTs = usedAt;
      devs.forEach(d => {
        const seen = Number(d && d.last_seen_at || 0);
        if (Number.isFinite(seen) && seen > latestTs) latestTs = seen;
      });
      if (latestTs > 0 && latestTs <= nowTs + 60000) {
        const el = personElapsedText(Math.max(0, nowTs - latestTs));
        const ageLabel = el === '방금' ? '방금' : `${el} 전`;
        return `<span class="badge ok tabular-nums" data-noref="status">들어옴 · ${esc(ageLabel)}</span>`;
      }
      return '<span class="badge ok" data-noref="status">들어옴</span>';
    }
    return '<span class="badge warn" data-noref="status">아직 안 들어옴</span>';
  }

  function buildPersonInviteMessage(label, url, expiresAt) {
    const name = String(label || '팀원').trim();
    const expTxt = expiresAt ? ` (${fmtCompactDate(expiresAt)}까지)` : '';
    return `안녕하세요 ${name}님, peers-team 작업 공간에 초대합니다.\n아래 1회용 링크로 들어오시면 배정된 할일을 바로 확인하실 수 있어요.${expTxt}\n\n${url}`;
  }

  function personDeviceSummaryHtml(p) {
    const devs = Array.isArray(p.devices) ? p.devices.filter(d => !isDeviceRevoked(d)) : [];
    if (!devs.length) return '<span class="badge" data-noref="no-device">연결 컴퓨터 없음</span>';
    const dc = summarizeDevicePresence(devs);
    const online = dc.online;
    const latest = devs.find(d => isDeviceOnline(d)) || devs[0];
    const nameTxt = online ? ` · ${esc(latest && latest.display_name || '컴퓨터')}` : '';
    const quietTxt = dc.quiet > 0 ? ` · 신호 없음 ${dc.quiet}` : '';
    return `<span class="badge ${online ? 'ok' : (dc.quiet > 0 ? 'warn' : '')} tabular-nums" title="참여 컴퓨터 ${dc.total}대 중 켜짐 ${online}대">컴퓨터 ${dc.total}대 · 켜짐 ${online}${quietTxt}${nameTxt}</span>`;
  }

  function renderInvitedPeopleHtml(mobDevPane) {
    const people = invitedPeopleList();
    const scoped = Boolean(state.projectId);
    const hiddenOnMobile = !scoped && mobDevPane === 'topo';
    const nowTs = Date.now();
    const signOn = Boolean(state.peopleSignInEnabled);
    const join = state._lastJoinUrl && state._lastJoinUrl.url ? state._lastJoinUrl : null;
    const projects = state.projects || [];
    const warnHtml = signOn ? '' : `
      <div class="uxi-people-warn" role="alert">
        <b>${icoSvg('lock', 13)} 초대 링크를 만들려면 먼저 로그인 필수를 켜야 합니다</b>
        <span>기기 로그인 설정에서 켠 뒤 다시 시도해 주세요.</span>
        <div class="uxi-people-warn-acts">
          <button type="button" class="btn xs" data-people-open-access style="min-height:44px">${icoSvg('gear', 12)} 로그인 기기 · QR 설정 열기</button>
        </div>
      </div>`;
    const loopbackWarnHtml = state.peopleIsLoopbackUrl ? `
      <div class="uxi-people-warn uxi-people-loopback-warn" role="alert" data-people-loopback-warn>
        <b>${icoSvg('alert', 13)} 초대 주소가 로컬이라 외부에서 접속할 수 없습니다</b>
        <span>${esc(state.peopleUrlWarning || 'public_url을 외부에서 접속 가능한 주소로 설정하세요.')}</span>
      </div>` : '';
    const joinHtml = join ? `
      <div class="uxi-join-result" role="status">
        <b>${icoSvg('check', 12)} ${esc(join.label)} 초대 링크가 만들어졌습니다 (1회용)</b>
        <div class="uxi-join-row">
          <input type="text" class="mono" readonly value="${esc(join.url)}" aria-label="1회용 초대 링크" onclick="this.select()">
          <button type="button" class="btn sm primary" data-people-copy-join style="min-height:44px">${icoSvg('clipboard', 12)} 초대 메시지 복사</button>
        </div>
        <span class="muted">인사말과 링크가 함께 복사됩니다 · 만료: ${fmtCompactDate(join.expiresAt)}</span>
      </div>` : '';
    const inviteProjChecks = projects.length ? projects.map(pr => `
      <label class="uxi-people-proj">
        <input type="checkbox" data-people-invite-proj value="${esc(pr.project_id)}" ${state.projectId === pr.project_id ? 'checked' : ''}>
        <span>${esc(pr.name || '프로젝트')}</span>
      </label>`).join('') : '<span class="uxi-roster-empty">등록된 프로젝트가 없습니다.</span>';
    const inviteBtnAttrs = signOn ? '' : ' disabled title="로그인 필수를 먼저 켜야 합니다" aria-disabled="true"';
    const cards = people.map(p => {
      const pid = String(p.person_id || '');
      const active = String(p.status || '') !== 'removed';
      const col = peerColor(pid);
      const displayName = String(p.display_name || '팀원').trim();
      const projIds = new Set((Array.isArray(p.projects) ? p.projects : []).map(x => x.project_id));
      const projToggles = projects.length ? projects.map(pr => `
        <label class="uxi-people-proj sm">
          <input type="checkbox" data-person-proj="${esc(pid)}" value="${esc(pr.project_id)}" ${projIds.has(pr.project_id) ? 'checked' : ''}>
          <span>${esc(pr.name || '프로젝트')}</span>
        </label>`).join('') : '<span class="uxi-roster-empty">프로젝트가 아직 없습니다.</span>';
      return `
        <article class="uxi-member-card uxi-person-card${active ? '' : ' is-removed'}" data-person-card="${esc(pid)}">
          <div class="uxi-member-head">
            <span class="uxi-member-avatar" style="background:${col.bg}" aria-hidden="true">${esc(peerInitials(displayName))}</span>
            <div class="uxi-member-idbox">
              <button type="button" class="insp-ref-row-title" data-ref="person:${esc(pid)}" style="font-weight:700">${esc(displayName)}</button>
              <span class="muted">사람 · 초대 ${fmtTimeAgo(p.created_at)}</span>
            </div>
            <div class="uxi-member-statuses">
              ${personUnifiedStatusBadgeHtml(p, nowTs)}
            </div>
          </div>
          <div class="uxi-person-dev-row">${personDeviceSummaryHtml(p)}</div>
          ${active ? `
          <details class="mob-edit-disclosure" style="margin-top:6px">
            <summary class="mob-edit-summary">관리 · 프로젝트 접근 <span class="mob-edit-chev" aria-hidden="true">▾</span></summary>
            <div class="mob-edit-body">
              <div class="uxi-roster-block uxi-person-projects">
                <div class="uxi-roster-block-head"><span>프로젝트 접근</span><button type="button" class="btn xs" data-person-save="${esc(pid)}" data-person-name="${esc(displayName)}" disabled>저장</button></div>
                <div class="uxi-people-proj-list">${projToggles}</div>
              </div>
              <div class="uxi-member-actions">
                <button type="button" class="btn xs" data-person-newlink="${esc(pid)}" data-person-name="${esc(displayName)}" title="새 1회용 링크를 발급합니다">${icoSvg('link', 11)} 새 링크</button>
                <button type="button" class="btn xs danger-outline" data-person-remove="${esc(pid)}" data-person-name="${esc(displayName)}">내보내기</button>
              </div>
            </div>
          </details>` : ''}
        </article>`;
    }).join('');
    return `
      <section class="uxi-proj-roster uxi-roster-sec uxi-people-sec" id="peopleSection" data-mob-hidden="${hiddenOnMobile ? '1' : '0'}" aria-label="초대한 사람 관리">
        <div class="uxi-roster-head">
          <div class="uxi-roster-titlebox">
            <h2 class="sec-title">초대한 사람 <span class="badge cyan tabular-nums">${people.length}명</span></h2>
          </div>
        </div>
        ${joinHtml}
        <details class="mob-edit-disclosure" id="peopleInviteDisclosure"${(!signOn || state.peopleIsLoopbackUrl || !people.length) ? ' open' : ''} style="margin-bottom:8px">
          <summary class="mob-edit-summary">${icoSvg('link', 12)} 사람 초대하기 <span class="mob-edit-chev" aria-hidden="true">▾</span></summary>
          <div class="mob-edit-body">
            ${warnHtml}
            ${loopbackWarnHtml}
            <div class="uxi-people-form" role="group" aria-label="팀원 초대 링크 만들기">
              <div class="uxi-people-form-fields">
                <input type="text" id="peopleInviteName" maxlength="40" placeholder="표시 이름 (예: 홍길동)" autocomplete="off" aria-label="초대할 팀원 표시 이름">
                <button type="button" class="btn sm primary" id="btnPeopleInvite"${inviteBtnAttrs} style="min-height:44px">${icoSvg('link', 12)} 초대 링크 만들기</button>
              </div>
              <div class="uxi-people-proj-list">${inviteProjChecks}</div>
              <span class="uxi-people-form-note">체크한 프로젝트에만 접근할 수 있는 1회용 링크가 만들어집니다.</span>
            </div>
          </div>
        </details>
        ${people.length ? `<div class="uxi-member-grid">${cards}</div>` : `
          <div class="uxi-roster-emptybox">
            <b>아직 초대한 사람이 없습니다.</b>
            <span>위 입력란에 이름을 적고 초대 링크를 만들어 보내 보세요.</span>
          </div>`}
      </section>`;
  }

  function bindInvitedPeopleEvents(el) {
    el.querySelector('#btnPeopleInvite')?.addEventListener('click', async () => {
      const nameInput = el.querySelector('#peopleInviteName');
      const displayName = String(nameInput && nameInput.value || '').trim();
      if (!displayName) {
        toast('초대할 팀원의 표시 이름을 입력해 주세요.', 'err');
        if (nameInput) nameInput.focus();
        return;
      }
      const projectIds = [...el.querySelectorAll('[data-people-invite-proj]:checked')].map(x => x.value);
      const btn = el.querySelector('#btnPeopleInvite');
      if (btn) { btn.disabled = true; btn.textContent = '만드는 중...'; }
      try {
        const r = await api('/api/people/invite', { method: 'POST', body: JSON.stringify({ display_name: displayName, project_ids: projectIds }) });
        rememberJoinUrl(r.display_name || displayName, r.join_url, r.expires_at);
        toast(`${displayName} 팀원 초대 링크가 만들어졌습니다. 링크를 복사해 전달해 주세요.`, 'ok');
        if (nameInput) nameInput.value = '';
        await refreshPeopleData();
        renderDevicesView(el);
      } catch (err) {
        toast(err.status === 409 ? '초대를 만들려면 먼저 로그인 필수(Require Sign-In)를 켜야 합니다.' : err.message, 'err');
        if (btn) { btn.disabled = false; btn.textContent = '초대 링크 만들기'; }
      }
    });
    el.querySelector('[data-people-open-access]')?.addEventListener('click', () => openDeviceAccessModal());
    el.querySelectorAll('[data-people-copy-join]').forEach(btn => btn.addEventListener('click', async () => {
      const join = state._lastJoinUrl;
      const url = String(join && join.url || '');
      if (!url) return;
      const message = buildPersonInviteMessage(join.label, url, join.expiresAt);
      try {
        if (navigator.clipboard && navigator.clipboard.writeText) {
          await navigator.clipboard.writeText(message);
        } else {
          const ta = document.createElement('textarea');
          ta.value = message;
          document.body.appendChild(ta);
          ta.select();
          document.execCommand('copy');
          ta.remove();
        }
        toast('초대 메시지가 클립보드에 복사되었습니다.', 'ok');
      } catch { toast('복사에 실패했습니다. 링크를 직접 선택해 복사해 주세요.', 'err'); }
    }));
    el.querySelectorAll('[data-person-proj]').forEach(inp => inp.addEventListener('change', () => {
      const card = inp.closest('[data-person-card]');
      const saveBtn = card && card.querySelector('[data-person-save]');
      if (saveBtn) saveBtn.disabled = false;
    }));
    el.querySelectorAll('[data-person-save]').forEach(btn => btn.addEventListener('click', async () => {
      const pid = btn.dataset.personSave;
      const card = btn.closest('[data-person-card]');
      if (!pid || !card) return;
      const projectIds = [...card.querySelectorAll('[data-person-proj]:checked')].map(x => x.value);
      btn.disabled = true;
      try {
        await api(`/api/people/${encodeURIComponent(pid)}/projects`, { method: 'PUT', body: JSON.stringify({ project_ids: projectIds }) });
        toast(`${btn.dataset.personName || pid} 팀원의 프로젝트 접근을 저장했습니다.`, 'ok');
        await refreshPeopleData();
        renderDevicesView(el);
      } catch (err) { toast(err.message, 'err'); btn.disabled = false; }
    }));
    el.querySelectorAll('[data-person-newlink]').forEach(btn => btn.addEventListener('click', async () => {
      const pid = btn.dataset.personNewlink;
      if (!pid) return;
      btn.disabled = true;
      try {
        const r = await api(`/api/people/${encodeURIComponent(pid)}/invite`, { method: 'POST', body: JSON.stringify({}) });
        rememberJoinUrl(btn.dataset.personName || pid, r.join_url, r.expires_at);
        toast('새 1회용 초대 링크가 만들어졌습니다. 기존 링크는 무효화됩니다.', 'ok');
        await refreshPeopleData();
        renderDevicesView(el);
      } catch (err) {
        toast(err.status === 409 ? '새 링크를 만들려면 먼저 로그인 필수(Require Sign-In)를 켜야 합니다.' : err.message, 'err');
        btn.disabled = false;
      }
    }));
    el.querySelectorAll('[data-person-remove]').forEach(btn => btn.addEventListener('click', async () => {
      const pid = btn.dataset.personRemove;
      const name = btn.dataset.personName || pid;
      if (!pid) return;
      if (!confirm(`${name} 팀원을 콘솔에서 내보낼까요?\n\n· 이 팀원의 컴퓨터 연결이 해지되어 더 이상 접근할 수 없습니다.\n· 맡은 할일은 담당이 해제되며 이력은 남습니다.`)) return;
      try {
        await api(`/api/people/${encodeURIComponent(pid)}`, { method: 'DELETE' });
        toast(`${name} 팀원을 내보냈습니다.`, 'ok');
        await refreshPeopleData();
        renderDevicesView(el);
      } catch (err) { toast(err.message, 'err'); }
    }));
  }

  function formatDeviceLastSeenKo(d, nowTs) {
    const raw = Number(d && d.last_seen_at || 0);
    if (!Number.isFinite(raw) || raw <= 0) return '신호 없음';
    const ms = raw < 1e12 ? raw * 1000 : raw;
    const elapsed = personElapsedText(Math.max(0, nowTs - ms));
    return elapsed === '방금' ? '방금' : `${elapsed} 전`;
  }

  function cleanDirLabel(raw, fallback = '에이전트') {
    const s = String(raw || '').trim();
    if (!s || /^(?:mcp-|dev-|per-|tsk-|prj-|ms-|ar-|thr-)/i.test(s)) return fallback;
    return s;
  }

  function renderUnifiedDirectoryHtml({ devs, people, participants, nowTs, mobDevPane, projectScoped, quietCnt, hbClass, inferDevOs }) {
    const hiddenOnMobile = !projectScoped && mobDevPane === 'topo';
    const signOn = Boolean(state.peopleSignInEnabled);
    const join = state._lastJoinUrl && state._lastJoinUrl.url ? state._lastJoinUrl : null;
    const projects = state.projects || [];
    const seenNamesCount = new Set();

    const partByPeer = new Map();
    const partByHost = new Map();
    (participants || []).forEach(pt => {
      if (!pt) return;
      if (pt.peer_id) partByPeer.set(String(pt.peer_id), pt);
      if (pt.host_id) {
        const arr = partByHost.get(String(pt.host_id)) || [];
        arr.push(pt);
        partByHost.set(String(pt.host_id), arr);
      }
    });

    const devById = new Map();
    (devs || []).forEach(d => {
      if (d && d.host_id) devById.set(String(d.host_id), d);
    });

    const ownerPersonByHost = new Map();
    const personDevsMap = new Map();
    (people || []).forEach(p => {
      const pid = String(p && p.person_id || '').trim();
      if (!pid) return;
      const owned = [];
      const rawPDevs = Array.isArray(p.devices) ? p.devices.filter(d => d && !isDeviceRevoked(d)) : [];
      rawPDevs.forEach(pd => {
        const hid = String(pd.host_id || '').trim();
        if (!hid) return;
        const full = devById.get(hid) || null;
        if (!full) return;
        if (!ownerPersonByHost.has(hid)) {
          ownerPersonByHost.set(hid, pid);
          owned.push(full);
        }
      });
      personDevsMap.set(pid, owned);
    });
    (devs || []).forEach(d => {
      if (!d || !d.host_id) return;
      const hid = String(d.host_id);
      if (ownerPersonByHost.has(hid)) return;
      const directPid = String(d.person_id || d.owner_person_id || '').trim();
      if (directPid && personDevsMap.has(directPid)) {
        ownerPersonByHost.set(hid, directPid);
        personDevsMap.get(directPid).push(d);
      }
    });

    const standaloneDevs = (devs || []).filter(d => d && d.host_id && !ownerPersonByHost.has(String(d.host_id)));

    const renderCurrentTaskHtml = (tasks) => {
      const list = Array.isArray(tasks) ? tasks.filter(Boolean) : [];
      if (!list.length) return '<span class="muted" data-noref="idle">쉬는 중</span>';
      const top = list[0];
      const tid = String(top.task_id || '').trim();
      const title = truncText(top.title || '할일', 30);
      const more = list.length > 1 ? ` <span class="muted tabular-nums" data-noref="task-more">+${list.length - 1}</span>` : '';
      return tid
        ? `<button type="button" class="uxi-roster-chip task" data-roster-task="${esc(tid)}" data-ref="task:${esc(tid)}" title="할일 상세 보기"><span class="uxi-roster-chip-title">${esc(title)}</span></button>${more}`
        : `<span data-noref="task-title">${esc(title)}</span>${more}`;
    };

    const renderAgentChildRow = (m, d, hb, lastSeenTxt) => {
      const peer = String(m.peer_id || '').trim();
      const pt = partByPeer.get(peer) || null;
      const roleTxt = humanRoleLabel(m.role || (pt && pt.project_role) || 'coder');
      const rawName = (m.display_name && !/^mcp-/i.test(m.display_name))
        ? m.display_name
        : ((pt && pt.display_name && !/^mcp-/i.test(pt.display_name)) ? pt.display_name : roleTxt);
      const name = cleanDirLabel(rawName, roleTxt);
      const pTasks = (pt && Array.isArray(pt.active_tasks) && pt.active_tasks.length)
        ? pt.active_tasks
        : (state.tasks || []).filter(t => t && t.assignee_id === peer && !isHumanAssignedTask(t) && !['done', 'human_closed', 'cancelled'].includes(String(t.status || '').toLowerCase()));
      const col = peerColor(peer || name);
      const explicit = Boolean(pt && pt.source === 'explicit');
      return `
        <div class="uxi-member-head" style="padding:8px 10px;border-top:1px solid var(--border);gap:8px;flex-wrap:wrap">
          <span class="uxi-member-avatar" style="background:${col.bg};width:26px;height:26px;font-size:10px" aria-hidden="true">${esc(peerInitials(name))}</span>
          <div class="uxi-member-idbox" style="min-width:0;flex:1">
            <button type="button" class="insp-ref-row-title" data-ref="person:${esc(peer)}" style="font-weight:700">${esc(name)}</button>
            <div style="display:flex;align-items:center;gap:6px;flex-wrap:wrap;font-size:12px">
              ${renderCurrentTaskHtml(pTasks)}
              <span class="muted tabular-nums" data-noref="last-seen">${esc(lastSeenTxt)}</span>
            </div>
          </div>
          <div class="uxi-member-statuses" style="gap:6px">
            <span class="badge ${hb.cls}" data-noref="status">${esc(hb.lbl)}</span>
            ${projectScoped && pt ? `
              <details class="w2-member-menu">
                <summary title="에이전트 관리" aria-label="${esc(name)} 관리 메뉴">⋯</summary>
                <div class="w2-member-menu-pop" role="menu" onclick="event.stopPropagation()">
                  <button type="button" class="btn xs ghost" role="menuitem" data-roster-edit="${esc(peer)}">역할·영역 수정</button>
                  ${explicit ? `<button type="button" class="btn xs danger-outline" role="menuitem" data-roster-delete="${esc(peer)}">프로젝트에서 제외</button>` : ''}
                </div>
              </details>` : ''}
          </div>
        </div>`;
    };

    const renderDeviceRow = (d, opts = {}) => {
      const hb = hbClass(d);
      const dMembers = Array.isArray(d.members) ? d.members.filter(Boolean) : [];
      const activeDevTasks = getActiveDeviceTasks(d);
      const handoffCnt = activeDevTasks.length;
      const isOnline = hb.presence === 'online';
      const devName = cleanDirLabel(d.display_name, inferDevOs(d) || '컴퓨터');
      const lastSeenTxt = formatDeviceLastSeenKo(d, nowTs);
      const parentNameLow = String(opts.parentName || '').trim().toLowerCase();
      const singleMember = dMembers.length === 1 ? dMembers[0] : null;
      const multiMembers = dMembers.length >= 2;
      const singlePt = singleMember ? (partByPeer.get(String(singleMember.peer_id || '')) || null) : null;

      let rowLabel = devName;
      let refKind = 'device';
      let refId = String(d.host_id || '');
      let roleHint = '';
      if (singleMember) {
        const mRole = humanRoleLabel(singleMember.role || (singlePt && singlePt.project_role) || 'coder');
        const mClean = cleanDirLabel(singleMember.display_name, '');
        if (parentNameLow && devName.toLowerCase() === parentNameLow) {
          rowLabel = mClean && mClean.toLowerCase() !== parentNameLow ? mClean : mRole;
          refKind = 'person';
          refId = String(singleMember.peer_id || d.host_id || '');
        } else if (mClean && mClean.toLowerCase() !== devName.toLowerCase() && mClean.toLowerCase() !== parentNameLow) {
          rowLabel = devName;
          roleHint = mRole;
        }
      }
      const normKey = `${rowLabel.toLowerCase()}`;
      if (seenNamesCount.has(normKey) && singleMember) {
        const altRole = humanRoleLabel(singleMember.role || 'coder');
        if (altRole && !seenNamesCount.has(altRole.toLowerCase())) roleHint = roleHint || altRole;
      }
      seenNamesCount.add(normKey);

      const singleTasks = singleMember
        ? ((singlePt && Array.isArray(singlePt.active_tasks) && singlePt.active_tasks.length)
          ? singlePt.active_tasks
          : activeDevTasks)
        : activeDevTasks;

      const actionsHtml = `
        <div class="mob-dev-card-acts" style="gap:6px;flex-wrap:wrap;align-items:center">
          ${hb.quiet && handoffCnt > 0 ? `<button type="button" class="btn xs danger" data-dev-handoff="${esc(d.host_id)}" style="min-height:36px">할일 ${handoffCnt}개 넘기기</button>` : ''}
          <button type="button" class="btn xs ghost mob-dev-manage-chip" data-mob-dev-manage="${esc(d.host_id)}" aria-label="${esc(rowLabel)} 상세 열기" style="min-height:36px">관리 ⋯</button>
        </div>`;

      return `
        <article class="mob-dev-card" data-mob-dev-card="${esc(d.host_id)}"${opts.nested ? ' style="box-shadow:none;background:var(--surface-2)"' : ''}>
          <div class="mob-dev-card-head" style="flex-wrap:wrap;gap:8px">
            <div class="mob-dev-card-title-row" style="min-width:0;flex:1;flex-wrap:wrap;gap:6px">
              <span class="dot ${hb.dot || (isOnline ? 'ok' : 'stale')} ${isOnline ? 'pulse' : ''}" aria-hidden="true"></span>
              <button type="button" class="insp-ref-row-title mob-dev-card-title" data-ref="${esc(`${refKind}:${refId}`)}" style="font-weight:700">${esc(rowLabel)}</button>
              ${roleHint ? `<span class="muted" style="font-size:12px" data-noref="role">${esc(roleHint)}</span>` : ''}
              ${deviceProjectBadgeHtml(d)}
            </div>
            <div style="display:flex;align-items:center;gap:6px;flex-wrap:wrap">
              <span class="badge ${hb.cls}" data-noref="status">${esc(hb.lbl)}</span>
              <span class="mob-dev-hb-time tabular-nums" data-noref="last-seen">${esc(lastSeenTxt)}</span>
            </div>
          </div>
          <div class="mob-dev-card-meta" style="display:flex;align-items:center;justify-content:space-between;gap:8px;flex-wrap:wrap">
            <div style="display:flex;align-items:center;gap:6px;flex-wrap:wrap;min-width:0">
              ${multiMembers ? `<span class="muted tabular-nums" data-noref="task-count">맡은 할일 ${handoffCnt}개</span>` : renderCurrentTaskHtml(singleTasks)}
            </div>
            ${actionsHtml}
          </div>
          ${multiMembers ? `
            <details class="mob-edit-disclosure" style="margin-top:6px">
              <summary class="mob-edit-summary">에이전트 ${dMembers.length}명 펼쳐 보기 <span class="mob-edit-chev" aria-hidden="true">▾</span></summary>
              <div class="mob-edit-body" style="padding:2px 0 0">${dMembers.map(m => renderAgentChildRow(m, d, hb, lastSeenTxt)).join('')}</div>
            </details>` : ''}
        </article>`;
    };

    const warnHtml = signOn ? '' : `
      <div class="uxi-people-warn" role="alert">
        <b>${icoSvg('lock', 13)} 초대 링크를 만들려면 먼저 로그인 필수를 켜야 합니다</b>
        <span>기기 로그인 설정에서 켠 뒤 다시 시도해 주세요.</span>
        <div class="uxi-people-warn-acts">
          <button type="button" class="btn xs" data-people-open-access style="min-height:44px">${icoSvg('gear', 12)} 로그인 기기 · QR 설정 열기</button>
        </div>
      </div>`;
    const loopbackWarnHtml = state.peopleIsLoopbackUrl ? `
      <div class="uxi-people-warn uxi-people-loopback-warn" role="alert" data-people-loopback-warn>
        <b>${icoSvg('alert', 13)} 초대 주소가 로컬이라 외부에서 접속할 수 없습니다</b>
        <span>${esc(state.peopleUrlWarning || 'public_url을 외부에서 접속 가능한 주소로 설정하세요.')}</span>
      </div>` : '';
    const joinHtml = join ? `
      <div class="uxi-join-result" role="status">
        <b>${icoSvg('check', 12)} ${esc(join.label)} 초대 링크가 만들어졌습니다 (1회용)</b>
        <div class="uxi-join-row">
          <input type="text" class="mono" readonly value="${esc(join.url)}" aria-label="1회용 초대 링크" onclick="this.select()">
          <button type="button" class="btn sm primary" data-people-copy-join style="min-height:44px">${icoSvg('clipboard', 12)} 초대 메시지 복사</button>
        </div>
        <span class="muted">인사말과 링크가 함께 복사됩니다 · 만료: ${fmtCompactDate(join.expiresAt)}</span>
      </div>` : '';
    const inviteProjChecks = projects.length ? projects.map(pr => `
      <label class="uxi-people-proj">
        <input type="checkbox" data-people-invite-proj value="${esc(pr.project_id)}" ${state.projectId === pr.project_id ? 'checked' : ''}>
        <span>${esc(pr.name || '프로젝트')}</span>
      </label>`).join('') : '<span class="uxi-roster-empty">등록된 프로젝트가 없습니다.</span>';
    const inviteBtnAttrs = signOn ? '' : ' disabled title="로그인 필수를 먼저 켜야 합니다" aria-disabled="true"';

    const peopleEntriesHtml = (people || []).map(p => {
      const pid = String(p.person_id || '');
      const active = String(p.status || '') !== 'removed';
      const col = peerColor(pid);
      const displayName = String(p.display_name || '팀원').trim();
      seenNamesCount.add(displayName.toLowerCase());
      const childDevs = personDevsMap.get(pid) || [];
      const projIds = new Set((Array.isArray(p.projects) ? p.projects : []).map(x => x.project_id));
      const projToggles = projects.length ? projects.map(pr => `
        <label class="uxi-people-proj sm">
          <input type="checkbox" data-person-proj="${esc(pid)}" value="${esc(pr.project_id)}" ${projIds.has(pr.project_id) ? 'checked' : ''}>
          <span>${esc(pr.name || '프로젝트')}</span>
        </label>`).join('') : '<span class="uxi-roster-empty">프로젝트가 아직 없습니다.</span>';
      const latestSeenMs = childDevs.reduce((acc, cd) => Math.max(acc, Number(cd && cd.last_seen_at || 0)), Number(p && p.invite && p.invite.used_at || 0));
      const personSeenTxt = latestSeenMs > 0
        ? formatDeviceLastSeenKo({ last_seen_at: latestSeenMs }, nowTs)
        : '';
      return `
        <article class="uxi-member-card uxi-person-card${active ? '' : ' is-removed'}" data-person-card="${esc(pid)}">
          <div class="uxi-member-head">
            <span class="uxi-member-avatar" style="background:${col.bg}" aria-hidden="true">${esc(peerInitials(displayName))}</span>
            <div class="uxi-member-idbox">
              <button type="button" class="insp-ref-row-title" data-ref="person:${esc(pid)}" style="font-weight:700">${esc(displayName)}</button>
              <span class="muted tabular-nums">사람${personSeenTxt ? ` · ${esc(personSeenTxt)}` : ''}</span>
            </div>
            <div class="uxi-member-statuses">
              ${personUnifiedStatusBadgeHtml(p, nowTs)}
            </div>
          </div>
          ${childDevs.length ? `
            <div class="uxi-person-child-devs" style="margin-top:8px;margin-left:14px;padding-left:12px;border-left:2px solid var(--border);display:flex;flex-direction:column;gap:6px">
              ${childDevs.map(cd => renderDeviceRow(cd, { nested: true, parentName: displayName })).join('')}
            </div>` : ''}
          ${active ? `
          <details class="mob-edit-disclosure" style="margin-top:6px">
            <summary class="mob-edit-summary">관리 · 프로젝트 접근 <span class="mob-edit-chev" aria-hidden="true">▾</span></summary>
            <div class="mob-edit-body">
              <div class="uxi-roster-block uxi-person-projects">
                <div class="uxi-roster-block-head"><span>프로젝트 접근</span><button type="button" class="btn xs" data-person-save="${esc(pid)}" data-person-name="${esc(displayName)}" disabled>저장</button></div>
                <div class="uxi-people-proj-list">${projToggles}</div>
              </div>
              <div class="uxi-member-actions">
                <button type="button" class="btn xs" data-person-newlink="${esc(pid)}" data-person-name="${esc(displayName)}" title="새 1회용 링크를 발급합니다">${icoSvg('link', 11)} 새 링크</button>
                <button type="button" class="btn xs danger-outline" data-person-remove="${esc(pid)}" data-person-name="${esc(displayName)}">내보내기</button>
              </div>
            </div>
          </details>` : ''}
        </article>`;
    }).join('');

    const standaloneHtml = standaloneDevs.map(d => renderDeviceRow(d, { nested: false })).join('');
    const totalCount = (people ? people.length : 0) + standaloneDevs.length;

    return `
      <section class="uxi-proj-roster uxi-roster-sec uxi-people-sec" id="peopleSection" data-mob-hidden="${hiddenOnMobile ? '1' : '0'}" aria-label="사람과 컴퓨터 목록">
        <div class="uxi-roster-head">
          <div class="uxi-roster-titlebox">
            <h2 class="sec-title">사람과 컴퓨터 <span class="badge cyan tabular-nums">${totalCount}</span></h2>
          </div>
          <div style="display:flex;align-items:center;gap:6px;flex-wrap:wrap">
            ${(quietCnt > 0 || state.topoHideOffline) ? `<button type="button" class="btn xs ${state.topoHideOffline ? 'primary' : 'ghost'}" id="btnInlineHideOffline" aria-pressed="${state.topoHideOffline ? 'true' : 'false'}">${state.topoHideOffline ? '신호 없음 표시' : '신호 없음 숨기기'}</button>` : ''}
            <button type="button" class="btn sm" id="btnAssignProjMember" data-uxi-assign-member="1" style="min-height:40px">+ 참여자 배정</button>
          </div>
        </div>
        ${joinHtml}
        <details class="mob-edit-disclosure" id="peopleInviteDisclosure"${(!signOn || state.peopleIsLoopbackUrl || (!people.length && !devs.length)) ? ' open' : ''} style="margin-bottom:8px">
          <summary class="mob-edit-summary">${icoSvg('link', 12)} 사람 초대하기 <span class="mob-edit-chev" aria-hidden="true">▾</span></summary>
          <div class="mob-edit-body">
            ${warnHtml}
            ${loopbackWarnHtml}
            <div class="uxi-people-form" role="group" aria-label="팀원 초대 링크 만들기">
              <div class="uxi-people-form-fields">
                <input type="text" id="peopleInviteName" maxlength="40" placeholder="표시 이름 (예: 홍길동)" autocomplete="off" aria-label="초대할 팀원 표시 이름">
                <button type="button" class="btn sm primary" id="btnPeopleInvite"${inviteBtnAttrs} style="min-height:44px">${icoSvg('link', 12)} 초대 링크 만들기</button>
              </div>
              <div class="uxi-people-proj-list">${inviteProjChecks}</div>
              <span class="uxi-people-form-note">체크한 프로젝트에만 접근할 수 있는 1회용 링크가 만들어집니다.</span>
            </div>
          </div>
        </details>
        ${(peopleEntriesHtml || standaloneHtml) ? `
          <div class="dev-cards-grid" id="mobDevCardsSec">
            ${peopleEntriesHtml}
            ${standaloneHtml}
          </div>` : `
          <div class="uxi-roster-emptybox" id="mobDevCardsSec">
            <b>아직 참여한 사람이나 컴퓨터가 없습니다.</b>
            <span>사람을 초대하거나 첫 컴퓨터를 연결해 보세요.</span>
          </div>`}
      </section>`;
  }

  function renderDevicesView(el) {
    el.setAttribute('data-dev-desk', state.devDeskView || 'all');
    if (state._topoPrefsLoaded !== true) {
      state._topoPrefsLoaded = true;
      try { state.topoHideOffline = localStorage.getItem('pt.topo.hideOffline') === '1'; } catch {}
    }
    const allDevs = state.devices.filter(d => matchSearch(d.host_id, d.display_name, d.tailscale_ip));
    const projectScoped = Boolean(state.projectId);
    const participantPeers = projectParticipantPeerIds();
    const nowTs = Date.now();
    const hbClass = d => ptDevicePresenceDisplay(d, nowTs);
    const revokedAllDevs = allDevs.filter(d => isDeviceRevoked(d));
    const liveAllDevs = allDevs.filter(d => !isDeviceRevoked(d));
    const devCounts = summarizeDevicePresence(liveAllDevs, null, nowTs);
    const freshCnt = devCounts.online;
    const agingCnt = devCounts.slow;
    const quietCnt = devCounts.quiet;
    const totalLiveDevs = devCounts.total;
    const onlineDevs = freshCnt;
    const totalActiveTasks = liveAllDevs.reduce((s, d) => {
      const devQuiet = devicePresenceMeta(d, nowTs).quiet;
      return s + (d.members || []).reduce((mAcc, m) => {
        const rawActive = Number(m.active_tasks || 0);
        const quietTasks = (m.quiet_tasks !== undefined && m.quiet_tasks !== null && Number.isFinite(Number(m.quiet_tasks)))
          ? Math.max(0, Number(m.quiet_tasks))
          : (devQuiet ? rawActive : 0);
        return mAcc + Math.max(0, rawActive - quietTasks);
      }, 0);
    }, 0);
    const quietDevs = liveAllDevs.filter(d => hbClass(d).quiet);
    const devsBase = state.topoHideOffline ? liveAllDevs.filter(d => isDeviceOnline(d, nowTs)) : liveAllDevs;
    const devs = projectScoped && state.devShowProjectOnly ? devsBase.filter(deviceInCurrentProject) : devsBase;
    const revokedDevs = projectScoped && state.devShowProjectOnly ? revokedAllDevs.filter(deviceInCurrentProject) : revokedAllDevs;
    const brokerConnected = Boolean(state.brokerConnected || (state.overview && state.overview.broker_connected));
    const msgs = buildBridgeMessages();
    const totalMsgs = msgs.length;
    const deliveredCnt = msgs.filter(m => m.delivered).length;
    const queuedCnt = totalMsgs - deliveredCnt;
    const deliveryPct = brokerConnected && totalMsgs > 0 ? Math.round((deliveredCnt / totalMsgs) * 100) : null;

    const svgW = 960;
    const hubX = svgW / 2, hubTop = 18, hubW = 166, hubH = 54, hubBottom = hubTop + hubH;
    const maxPerRow = 4;
    const devW = 175, devH = 98, gapX = 28, colPitch = devW + gapX;

    const presenceRank = d => {
      const p = resolveDevicePresence(d, nowTs).presence;
      if (p === 'online') return 0;
      if (p === 'slow') return 1;
      if (p === 'silent') return 2;
      return 3;
    };
    // 온라인/활성 장치를 상단 행(Row 1) 우선 배치, 이후 나머지 장치 균형 멀티로우(최대 4대/행)
    const topoDevs = [...devs].sort((a, b) => presenceRank(a) - presenceRank(b));
    const rows = [];
    for (let i = 0; i < topoDevs.length; i += maxPerRow) {
      rows.push(topoDevs.slice(i, i + maxPerRow));
    }
    const isMultiRow = rows.length > 1;

    // 좌표 맵 (피어 링크 아크 & 메시지 버블 배치용)
    const peerCoords = new Map();
    peerCoords.set('teamd-hub', { x: hubX, y: hubTop + hubH / 2, bottomY: hubBottom, isHub: true });

    let cursorY = hubBottom + 42;
    let lastBusY = hubBottom;
    let lastRowBottom = hubBottom + 80;
    const rowSvgParts = [];

    rows.forEach((rowDevs, rIdx) => {
      const n = rowDevs.length;
      const rowPitch = (!isMultiRow && n <= 3)
        ? (n <= 1 ? 260 : Math.min(260, Math.floor((svgW - 120) / n)))
        : colPitch;
      const rowDevTop = cursorY;
      const rowDevBottom = rowDevTop + devH;
      const busY = rowDevTop - 20;
      lastBusY = busY;

      let rowMaxBottom = rowDevBottom;

      const rowNodesSvg = rowDevs.map((d, colIdx) => {
        const dx = hubX + (colIdx - (n - 1) / 2) * rowPitch;
        const devPres = hbClass(d);
        const online = devPres.presence === 'online';
        const members = d.members || [];
        const totalCap = members.reduce((s, m) => s + Number(m.capacity || 1), 0) || 1;
        const activeTasks = members.reduce((s, m) => s + Number(m.active_tasks || 0), 0);
        const leasePct = Math.min(100, Math.round((activeTasks / totalCap) * 100));
        const leaseCol = leasePct > 85 ? '#dc2626' : leasePct > 50 ? '#d97706' : '#10b981';
        const hbAge = (devPres.presence === 'online' || devPres.presence === 'slow') ? fmtTimeAgo(d.last_seen_at) : devPres.lbl;
        const isDevSel = state.selected?.type === 'device' && state.selected?.id === d.host_id;
        const rawOsFallback = (() => {
          const raw = `${d.os || ''} ${d.platform || ''} ${d.host_id || ''} ${d.display_name || ''}`.toLowerCase();
          if (raw.includes('mac') || raw.includes('darwin')) return 'macOS';
          if (raw.includes('win')) return 'Windows';
          if (raw.includes('linux') || raw.includes('ubuntu') || raw.includes('a1')) return 'Linux';
          return d.os || '컴퓨터';
        })();
        const devNameDisp = truncSvgText(d.display_name || d.hostname || rawOsFallback, 17);
        const cleanHostLbl = d.tailscale_ip
          || (d.hostname && !/^mcp-/i.test(d.hostname) ? d.hostname : '')
          || (d.host_id && !/^mcp-/i.test(d.host_id) ? d.host_id : '')
          || (d.display_name && !/^mcp-/i.test(d.display_name) ? d.display_name : '')
          || rawOsFallback;
        const devHostDisp = truncSvgText(cleanHostLbl, 15);

        const canHorizontalMembers = members.length <= 1 || (!isMultiRow && rowPitch >= members.length * 134 + 12);
        const memberNodes = members.map((m, mi) => {
          const modelFam = String(m.agent_id || 'openbot').split('-')[0];
          const isMemSel = state.selected?.type === 'member' && state.selected?.id === m.peer_id;
          const pCol = peerColor(m.peer_id);
          const peerQueued = msgs.filter(x => !x.delivered && (x.to_id === m.peer_id || x.from_id === m.peer_id)).length;
          const memOutProj = projectScoped && !participantPeers.has(String(m.peer_id || ''));
          const memOpacity = memOutProj ? ' opacity="0.45"' : '';
          const memLineOpacity = memOutProj ? '0.16' : '0.65';

          if (canHorizontalMembers) {
            const memW = 128, memH = 66, memTop = rowDevBottom + 24;
            const mx = dx + (mi - (members.length - 1) / 2) * 134;
            const memBottom = memTop + memH;
            rowMaxBottom = Math.max(rowMaxBottom, memBottom);
            peerCoords.set(m.peer_id, { x: mx, y: memTop + memH / 2, bottomY: memBottom, member: m, device: d });
            const peerDisp = truncSvgText(m.peer_id, 12);
            const roleDisp = truncSvgText(`${modelFam} · ${humanRoleLabel(m.role || 'coder')}`, 16);
            return `
              <line class="flow-line" x1="${dx}" y1="${rowDevBottom}" x2="${mx}" y2="${memTop - 4}" stroke="${pCol.bg}" stroke-opacity="${memLineOpacity}" stroke-width="1.6" stroke-dasharray="4 4" marker-end="url(#arrow-cyan)"/>
              <g class="topo-node" data-topo-member="${esc(m.peer_id)}" style="cursor:pointer"${memOpacity}>
                <title>${esc(m.peer_id)} (${esc(m.agent_id || '')} · ${esc(humanRoleLabel(m.role || 'coder'))})</title>
                <rect x="${mx - memW / 2}" y="${memTop}" width="${memW}" height="${memH}" rx="10" fill="var(--surface-2)" stroke="${isMemSel ? pCol.bg : 'var(--border-2)'}" stroke-width="${isMemSel ? 2.4 : 1.4}"/>
                <rect x="${mx - memW / 2}" y="${memTop}" width="4" height="${memH}" rx="2" fill="${pCol.bg}"/>
                <circle cx="${mx + memW / 2 - 10}" cy="${memTop + 12}" r="3.8" fill="${online ? 'var(--emerald)' : 'var(--muted)'}"/>
                <rect x="${mx - memW / 2 + 10}" y="${memTop + 9}" width="20" height="20" rx="6" fill="${pCol.bg}"/>
                <text x="${mx - memW / 2 + 20}" y="${memTop + 22.5}" text-anchor="middle" font-size="8" font-weight="800" font-family="monospace" fill="#ffffff">${esc(peerInitials(m.peer_id))}</text>
                <text x="${mx - memW / 2 + 35}" y="${memTop + 22.5}" font-size="9.5" font-weight="800" fill="${pCol.tx || pCol.bg}">${esc(peerDisp)}</text>
                <rect x="${mx - 54}" y="${memTop + 38}" width="108" height="16" rx="7" fill="${pCol.soft}" stroke="${pCol.bd}"/>
                <text x="${mx}" y="${memTop + 49}" text-anchor="middle" font-size="8.2" font-weight="700" font-family="monospace" fill="${pCol.tx || pCol.bg}">${esc(roleDisp)}</text>
                ${peerQueued > 0 ? `
                  <rect x="${mx + memW / 2 - 26}" y="${memTop - 9}" width="28" height="16" rx="8" fill="var(--amber-bg)" stroke="var(--amber-bd)"/>
                  <text x="${mx + memW / 2 - 12}" y="${memTop + 2}" text-anchor="middle" font-size="8.5" font-weight="800" font-family="monospace" fill="var(--amber)">Q${peerQueued}</text>
                ` : ''}
              </g>
            `;
          }

          // 멀티로우(4대/행)에서 단일 장치에 에이전트가 2명 이상일 때 열 경계 침범 방지를 위해 세로 스택 배치
          const memW = 152, memH = 44, memGapY = 6;
          const memTop = rowDevBottom + 20 + mi * (memH + memGapY);
          const mx = dx;
          const memBottom = memTop + memH;
          rowMaxBottom = Math.max(rowMaxBottom, memBottom);
          peerCoords.set(m.peer_id, { x: mx, y: memTop + memH / 2, bottomY: memBottom, member: m, device: d });
          const peerDisp = truncSvgText(m.peer_id, 15);
          const roleDisp = truncSvgText(`${modelFam} · ${humanRoleLabel(m.role || 'coder')}`, 18);
          return `
            ${mi === 0 ? `<line class="flow-line" x1="${dx}" y1="${rowDevBottom}" x2="${mx}" y2="${memTop - 4}" stroke="${pCol.bg}" stroke-opacity="${memLineOpacity}" stroke-width="1.6" stroke-dasharray="4 4" marker-end="url(#arrow-cyan)"/>` : ''}
            <g class="topo-node" data-topo-member="${esc(m.peer_id)}" style="cursor:pointer"${memOpacity}>
              <title>${esc(m.peer_id)} (${esc(m.agent_id || '')} · ${esc(humanRoleLabel(m.role || 'coder'))})</title>
              <rect x="${mx - memW / 2}" y="${memTop}" width="${memW}" height="${memH}" rx="9" fill="var(--surface-2)" stroke="${isMemSel ? pCol.bg : 'var(--border-2)'}" stroke-width="${isMemSel ? 2.4 : 1.4}"/>
              <rect x="${mx - memW / 2}" y="${memTop}" width="4" height="${memH}" rx="2" fill="${pCol.bg}"/>
              <circle cx="${mx + memW / 2 - 10}" cy="${memTop + 12}" r="3.4" fill="${online ? 'var(--emerald)' : 'var(--muted)'}"/>
              <rect x="${mx - memW / 2 + 10}" y="${memTop + 12}" width="18" height="18" rx="5" fill="${pCol.bg}"/>
              <text x="${mx - memW / 2 + 19}" y="${memTop + 24}" text-anchor="middle" font-size="7.5" font-weight="800" font-family="monospace" fill="#ffffff">${esc(peerInitials(m.peer_id))}</text>
              <text x="${mx - memW / 2 + 33}" y="${memTop + 19}" font-size="9.2" font-weight="800" fill="${pCol.tx || pCol.bg}">${esc(peerDisp)}</text>
              <text x="${mx - memW / 2 + 33}" y="${memTop + 34}" font-size="8" font-weight="700" font-family="monospace" fill="var(--soft)">${esc(roleDisp)}</text>
              ${peerQueued > 0 ? `
                <rect x="${mx + memW / 2 - 26}" y="${memTop - 8}" width="26" height="15" rx="7" fill="var(--amber-bg)" stroke="var(--amber-bd)"/>
                <text x="${mx + memW / 2 - 13}" y="${memTop + 2.5}" text-anchor="middle" font-size="8" font-weight="800" font-family="monospace" fill="var(--amber)">Q${peerQueued}</text>
              ` : ''}
            </g>
          `;
        }).join('');

        const devInProj = deviceInCurrentProject(d);
        const devOutProj = projectScoped && !devInProj;
        const devOpacity = devOutProj ? ' opacity="0.45"' : '';
        const devStroke = isDevSel ? 'var(--cyan)' : (projectScoped && devInProj ? 'var(--emerald)' : 'var(--border-2)');
        return `
          <path class="flow-line" d="M ${hubX} ${busY} L ${dx} ${busY} L ${dx} ${rowDevTop - 4}" fill="none" stroke="var(--cyan)" stroke-opacity="${devOutProj ? '0.24' : '1'}" stroke-width="1.8" stroke-dasharray="5 4" marker-end="url(#arrow-cyan)"/>
          <g class="topo-node" data-topo-dev="${esc(d.host_id)}" style="cursor:pointer"${devOpacity}>
            <title>${esc(d.display_name || d.host_id)} (${esc(d.host_id)}${d.tailscale_ip ? ` · ${esc(d.tailscale_ip)}` : ''}) · ${esc(devPres.lbl)}</title>
            <rect x="${dx - devW / 2}" y="${rowDevTop}" width="${devW}" height="${devH}" rx="12" fill="var(--surface-2)" stroke="${devStroke}" stroke-width="${isDevSel ? 2.4 : 1.6}"/>
            <rect x="${dx - 18}" y="${rowDevTop + 10}" width="36" height="22" rx="4" fill="var(--surface-3)" stroke="var(--soft)" stroke-width="1.3"/>
            <path d="M${dx - 8} ${rowDevTop + 36}h16M${dx} ${rowDevTop + 32}v4" stroke="var(--soft)" stroke-width="1.3"/>
            <circle cx="${dx + devW / 2 - 14}" cy="${rowDevTop + 14}" r="4.5" fill="${online ? 'var(--emerald)' : (devPres.presence === 'never' ? 'var(--muted)' : 'var(--amber)')}"/>
            <text x="${dx - devW / 2 + 12}" y="${rowDevTop + 17}" font-size="9" font-family="monospace" fill="var(--muted)">${esc(hbAge)}</text>
            <text x="${dx}" y="${rowDevTop + 53}" text-anchor="middle" font-size="11.5" font-weight="800" fill="var(--text)">${esc(devNameDisp)}</text>
            <text x="${dx}" y="${rowDevTop + 68}" text-anchor="middle" font-size="9.2" font-family="monospace" fill="var(--muted)">${esc(devHostDisp)} · 슬롯 ${activeTasks}/${totalCap}</text>
            <rect x="${dx - 64}" y="${rowDevTop + 78}" width="128" height="6" rx="3" fill="var(--surface-3)"/>
            <rect x="${dx - 64}" y="${rowDevTop + 78}" width="${Math.max(6, Math.round(128 * (leasePct / 100)))}" height="6" rx="3" fill="${leaseCol}"/>
          </g>
          ${memberNodes}
        `;
      }).join('');

      rowSvgParts.push(rowNodesSvg);
      lastRowBottom = rowMaxBottom;
      cursorY = rowMaxBottom + 46;
    });

    const hubSpineSvg = rows.length
      ? `<line class="flow-line" x1="${hubX}" y1="${hubBottom}" x2="${hubX}" y2="${lastBusY}" stroke="var(--cyan)" stroke-width="1.8" stroke-dasharray="5 4"/>`
      : '';
    const svgNodes = hubSpineSvg + rowSvgParts.join('');

    // 방향성 피어 링크 아크 (발신→수신 그라데이션 + 굵기 비례 + 인라인 배지)
    const pairMap = new Map();
    msgs.forEach(m => {
      if (!peerCoords.has(m.from_id) || !peerCoords.has(m.to_id) || m.from_id === m.to_id) return;
      if (m.from_id === 'teamd-hub' || m.to_id === 'teamd-hub') return;
      const key = `${m.from_id}->${m.to_id}`;
      const prev = pairMap.get(key) || { from: m.from_id, to: m.to_id, count: 0, queued: 0, lastAt: 0 };
      prev.count += 1;
      if (!m.delivered) prev.queued += 1;
      prev.lastAt = Math.max(prev.lastAt, Number(m.sent_at || 0));
      pairMap.set(key, prev);
    });

    const arcDefs = [];
    let maxArcY = lastRowBottom;
    const pairArcsSvg = state.topoPairLinks ? [...pairMap.values()].map((p, idx) => {
      const a = peerCoords.get(p.from);
      const b = peerCoords.get(p.to);
      const aY = (a.bottomY || (a.y + 34)) + 2;
      const bY = (b.bottomY || (b.y + 34)) + 2;
      const cFrom = peerColor(p.from).bg;
      const cTo = peerColor(p.to).bg;
      const gradId = `pbGrad${idx}`;
      const arrId = `pbArr${idx}`;
      arcDefs.push(`
        <linearGradient id="${gradId}" gradientUnits="userSpaceOnUse" x1="${a.x}" y1="${aY}" x2="${b.x}" y2="${bY}">
          <stop offset="0%" stop-color="${cFrom}"/>
          <stop offset="100%" stop-color="${cTo}"/>
        </linearGradient>
        <marker id="${arrId}" viewBox="0 0 10 10" refX="8" refY="5" markerWidth="6" markerHeight="6" orient="auto">
          <path d="M 0 1 L 10 5 L 0 9 z" fill="${cTo}"/>
        </marker>
      `);
      const midX = (a.x + b.x) / 2;
      const curveY = Math.max(aY, bY) + 32 + (idx % 3) * 16;
      maxArcY = Math.max(maxArcY, curveY + 8);
      const w = (1.6 + Math.min(2.6, p.count * 0.5)).toFixed(1);
      const badgeTxt = p.queued > 0 ? `queued ${p.queued}` : (fmtClockTime(p.lastAt) || `${p.count}건`);
      const isWarn = p.queued > 0;
      return `
        <g data-topo-pair="${esc(p.from)}|${esc(p.to)}" style="cursor:pointer">
          <path d="M ${a.x} ${aY} Q ${midX} ${curveY} ${b.x} ${bY}" fill="none" stroke="url(#${gradId})" stroke-width="${w}" marker-end="url(#${arrId})"/>
          <rect x="${midX - 34}" y="${curveY - 16}" width="68" height="17" rx="8" fill="${isWarn ? 'var(--amber-bg)' : 'var(--surface-2)'}" stroke="${isWarn ? 'var(--amber-bd)' : 'var(--border-2)'}"/>
          <text x="${midX}" y="${curveY - 5}" text-anchor="middle" font-size="8.5" font-weight="700" font-family="monospace" fill="${isWarn ? 'var(--amber)' : 'var(--soft)'}">${esc(badgeTxt)}</text>
        </g>
      `;
    }).join('') : '';

    // 실시간 메시지 버블 (중복 제거 후 마지막 행·아크 하단 좌/중/우 3개 슬롯에 비겹침 배치)
    const uniqueBubbleMsgs = [];
    const seenBubbleKeys = new Set();
    for (const m of msgs) {
      if (!peerCoords.has(m.from_id) && !peerCoords.has(m.to_id)) continue;
      if (m.from_id === 'teamd-hub' && m.to_id === 'teamd-hub') continue;
      const bKey = `${m.from_id}->${m.to_id}|${String(m.text || '').trim()}`;
      if (seenBubbleKeys.has(bKey)) continue;
      seenBubbleKeys.add(bKey);
      uniqueBubbleMsgs.push(m);
      if (uniqueBubbleMsgs.length >= 3) break;
    }

    const contentBottom = Math.max(lastRowBottom, maxArcY);
    const bubbleY = contentBottom + 28;
    const bubbleSlotsX = [42, 355, 668];
    const bubblesSvg = state.topoBubbles ? uniqueBubbleMsgs.map((latest, idx) => {
      const bw = 250, bh = 52;
      const bx = bubbleSlotsX[idx] ?? 42;
      const by = bubbleY;
      const anchorPos = peerCoords.get(latest.from_id) || peerCoords.get(latest.to_id) || { x: bx + bw / 2, bottomY: lastRowBottom };
      const anchorPid = peerCoords.has(latest.from_id) ? latest.from_id : latest.to_id;
      const anchorY = anchorPos.bottomY || (anchorPos.y + 34);
      const pColObj = peerColor(latest.from_id);
      const toColObj = peerColor(latest.to_id);
      const pCol = pColObj.bg;
      const pTxt = pColObj.tx || pColObj.bg;
      const toTxt = toColObj.tx || toColObj.bg;
      const rawTxt = String(latest.text || '');
      const line1 = rawTxt.slice(0, 32);
      const line2 = rawTxt.slice(32, 62);
      return `
        <g data-topo-member="${esc(anchorPid)}" style="cursor:pointer">
          <line x1="${anchorPos.x}" y1="${anchorY}" x2="${bx + bw / 2}" y2="${by}" stroke="${pCol}" stroke-opacity="0.32" stroke-dasharray="3 3" stroke-width="1.2"/>
          <rect x="${bx}" y="${by}" width="${bw}" height="${bh}" rx="10" fill="var(--surface-2)" stroke="${pCol}" stroke-width="1.5"/>
          <text x="${bx + 10}" y="${by + 15}" font-size="8.5" font-weight="800" font-family="monospace">
            <tspan fill="${pTxt}">${esc(truncSvgText(latest.from_id, 13))}</tspan>
            <tspan fill="var(--muted)"> → </tspan>
            <tspan fill="${toTxt}">${esc(truncSvgText(latest.to_id, 13))}</tspan>
          </text>
          <text x="${bx + 10}" y="${by + 30}" font-size="9.5" fill="var(--text)">${esc(line1)}</text>
          ${line2 ? `<text x="${bx + 10}" y="${by + 43}" font-size="9" fill="var(--soft)">${esc(line2)}${rawTxt.length > 62 ? '…' : ''}</text>` : ''}
        </g>
      `;
    }).join('') : '';

    const svgH = Math.max(420, state.topoBubbles && uniqueBubbleMsgs.length ? bubbleY + 52 + 22 : contentBottom + 32);
    const mobDevPane = state.mobDevPane || 'cards';
    const inferDevOs = (d) => {
      const raw = `${d.os || ''} ${d.platform || ''} ${d.host_id || ''} ${d.display_name || ''}`.toLowerCase();
      if (raw.includes('mac') || raw.includes('darwin')) return 'macOS';
      if (raw.includes('win')) return 'Windows';
      if (raw.includes('linux') || raw.includes('ubuntu') || raw.includes('a1')) return 'Linux';
      return d.os || 'Host';
    };

    const TEAM_STATUS_FILTER_META = {
      working: { label: '일하는 중', tone: 'ok' },
      silent: { label: '신호 없음', tone: 'warn' },
      blocked: { label: '막힘', tone: 'danger' },
      verify: { label: '검증 기다림', tone: 'info' },
      idle: { label: '쉬는 중', tone: 'muted' }
    };
    const teamFilterKey = String(state.teamStatusFilter || '').trim().toLowerCase();
    const teamFilterMeta = TEAM_STATUS_FILTER_META[teamFilterKey] || null;
    const filteredHomeParticipants = (teamFilterMeta && typeof buildCurrentHomeModel === 'function')
      ? (buildCurrentHomeModel(nowTs).participants || []).filter(p => p.statusLabel === teamFilterMeta.label)
      : null;
    const teamStatusFilterBarHtml = teamFilterMeta ? `
      <div class="dev-status-filter-bar" role="region" aria-label="참여자 상태 거르기">
        <div class="dev-status-filter-copy">
          <span class="hm-kind-pill sm tone-${esc(teamFilterMeta.tone)}">${esc(teamFilterMeta.label)}</span>
          <span class="tabular-nums"><b>${filteredHomeParticipants ? filteredHomeParticipants.length : 0}명</b> 표시 중</span>
        </div>
        <button type="button" class="btn xs" id="btnClearTeamStatusFilter">전체 보기</button>
      </div>` : '';
    const filteredParticipantsSectionHtml = teamFilterMeta ? `
      <section class="uxi-proj-roster uxi-roster-sec dev-filtered-participants" data-mob-hidden="0" aria-label="${esc(teamFilterMeta.label)} 참여자">
        ${filteredHomeParticipants && filteredHomeParticipants.length ? `<div class="uxi-member-grid">${filteredHomeParticipants.map(p => {
          const personRefId = p.refId || p.name;
          const col = peerColor(personRefId);
          const taskHtml = p.currentTaskId
            ? `<div class="uxi-roster-block"><div class="uxi-roster-block-head"><span>하는 일</span>${p.activeCount > 1 ? `<b class="tabular-nums">${p.activeCount}</b>` : ''}</div><div class="uxi-roster-chip-row"><button type="button" class="uxi-roster-chip task" data-ref="task:${esc(p.currentTaskId)}" title="할일 상세 보기"><span class="uxi-roster-chip-title">${esc(truncText(p.currentTaskTitle || p.currentWork, 28))}</span><span class="uxi-roster-chip-chev" aria-hidden="true">›</span></button></div></div>`
            : `<div class="muted" style="font-size:12px">${esc(p.currentWork || '지금 하는 일 없음')}</div>`;
          const compHtml = p.hostId
            ? `<button type="button" class="pt-ref-link" data-ref="device:${esc(p.hostId)}">${esc(p.computer)}</button>`
            : `<span>${esc(p.computer || (p.kind === 'human' ? '사람' : '컴퓨터'))}</span>`;
          return `<article class="uxi-member-card" data-filtered-person="${esc(personRefId)}">
            <div class="uxi-member-head">
              <span class="uxi-member-avatar" style="background:${col.bg}" aria-hidden="true">${esc(peerInitials(p.name || personRefId))}</span>
              <div class="uxi-member-idbox">
                <button type="button" class="insp-ref-row-title" data-ref="person:${esc(personRefId)}" style="font-weight:700">${esc(p.name)}</button>
                <span class="muted">${compHtml}${p.lastSignal ? ` · <span class="tabular-nums">${esc(p.lastSignal)}</span>` : ''}</span>
              </div>
              <div class="uxi-member-statuses">
                <span class="hm-kind-pill sm tone-${esc(p.statusTone || teamFilterMeta.tone)}">${esc(p.statusLabel)}</span>
              </div>
            </div>
            ${taskHtml}
          </article>`;
        }).join('')}</div>` : `
          <div class="uxi-roster-emptybox">
            <b>${esc(teamFilterMeta.label)} 상태인 참여자가 없어요.</b>
            <button type="button" class="btn sm" id="btnClearTeamStatusFilterEmpty">전체 보기</button>
          </div>`}
      </section>` : '';

    const unifiedDirHtml = teamFilterMeta ? '' : renderUnifiedDirectoryHtml({
      devs,
      people: invitedPeopleList(),
      participants: projectParticipantList(),
      nowTs,
      mobDevPane,
      projectScoped,
      quietCnt,
      hbClass,
      inferDevOs
    });
    const activeDirPane = mobDevPane !== 'topo';
    el.innerHTML = `
      <div class="toolbar dev-toolbar">
        <div class="toolbar-left">
          <h2 class="sec-title">팀 · 사람과 컴퓨터</h2>
        </div>
        <div class="toolbar-right dev-toolbar-acts">
          <div class="dev-cta-row">
            <button type="button" class="btn sm primary" id="btnTopInvitePerson" style="min-height:44px">사람 초대</button>
            <button type="button" class="btn sm" id="btnAddDevice" style="min-height:44px">컴퓨터 연결</button>
            <button type="button" class="btn sm ghost" id="btnOpenDeviceAccess" style="min-height:44px">${icoSvg('lock', 13)} 로그인 기기 · QR</button>
          </div>
          <button type="button" class="btn sm dev-proj-filter mob-hide-kbd ${state.devShowProjectOnly ? 'primary' : ''}" id="btnDevProjectOnly" ${projectScoped ? '' : 'hidden'} aria-pressed="${state.devShowProjectOnly ? 'true' : 'false'}">${state.devShowProjectOnly ? '이 프로젝트만 보는 중' : '이 프로젝트 컴퓨터만 보기'}</button>
        </div>
      </div>

      ${teamStatusFilterBarHtml}
      ${filteredParticipantsSectionHtml}

      <div class="mob-dev-seg" role="tablist" aria-label="팀 보기 전환"${teamFilterMeta ? ' hidden' : ''}>
        <button type="button" role="tab" aria-selected="${activeDirPane ? 'true' : 'false'}" class="${activeDirPane ? 'active' : ''}" data-mob-dev-pane="cards">사람과 컴퓨터</button>
        <button type="button" role="tab" aria-selected="${mobDevPane === 'topo' ? 'true' : 'false'}" class="${mobDevPane === 'topo' ? 'active' : ''}" data-mob-dev-pane="topo">연결 지도</button>
      </div>

      <div class="mob-dev-summary-strip mob-scroll-strip" data-mob-hidden="${!activeDirPane ? '1' : '0'}" role="region" aria-label="컴퓨터 요약">
        <span class="mob-dev-sum-txt tabular-nums">켜짐 <b>${onlineDevs}/${totalLiveDevs}</b>${quietCnt > 0 ? ` · 신호 없음 <b>${quietCnt}</b>` : ''} · 하는 중 할일 <b>${totalActiveTasks}건</b></span>
        <div class="mob-dev-sum-acts">
          <button type="button" class="mob-dev-sum-chip ${quietCnt > 0 ? 'has-stale' : ''}" id="btnMobDevQuiet" data-focus-quiet-dev="1"${quietCnt > 0 ? ' title="눌러서 신호 없는 컴퓨터 상세 열기"' : ' disabled'}>신호 없음 ${quietCnt}</button>
          ${(quietCnt > 0 || state.topoHideOffline) ? `<button type="button" class="mob-dev-sum-chip ${state.topoHideOffline ? 'active' : ''}" id="btnMobDevHideOffline" aria-pressed="${state.topoHideOffline ? 'true' : 'false'}" title="목록에서 신호 없는 컴퓨터 숨기기/표시">${state.topoHideOffline ? '숨김 해제' : '숨기기'}</button>` : ''}
          <button type="button" class="mob-dev-sum-chip" id="btnMobBrokerSync" aria-label="연결 상태 새로고침">↻</button>
        </div>
      </div>

      ${allDevs.length === 0 ? renderEmptyCoachingBox({
        title: '연결된 컴퓨터가 아직 없습니다',
        hint: '무설치 MCP URL과 토큰 한 줄로 컴퓨터를 바로 연결할 수 있습니다.',
        ctaAttr: 'data-empty-act="add-device"',
        ctaLabel: '첫 컴퓨터 연결하기',
        guideTab: 'mcp'
      }) : ''}

      ${unifiedDirHtml}

      ${revokedDevs.length ? `
        <details class="uxi-revoked-devices">
          <summary>해지된 컴퓨터 ${revokedDevs.length}대 보기</summary>
          <div class="uxi-revoked-dev-list">${revokedDevs.map(d => `<div class="uxi-revoked-dev-row"><span class="badge danger">해지됨</span><b>${esc(d.display_name || '컴퓨터')}</b><span class="muted">${esc(fmtTimeAgo(d.last_seen_at))}</span></div>`).join('')}</div>
        </details>` : ''}

      <details class="mob-edit-disclosure dev-fold-sec" id="devTopoDetails"${mobDevPane === 'topo' || state.mobTopoFullscreen ? ' open' : ''} style="margin-top:12px">
        <summary class="mob-edit-summary">연결 지도 · 에이전트 메시지 <span class="muted tabular-nums" style="font-weight:400;margin-left:6px">켜짐 ${onlineDevs}/${totalLiveDevs}${brokerConnected && totalMsgs > 0 ? ` · 메시지 ${totalMsgs}건` : ''}</span><span class="mob-edit-chev" aria-hidden="true">▾</span></summary>
        <div class="mob-edit-body">
          <div class="topo-box full-topo dev-topo-section ${state.topoPaused ? 'topo-paused' : ''} ${state.mobTopoFullscreen ? 'mob-fullscreen' : ''}" id="topoBox" data-mob-hidden="${mobDevPane !== 'topo' && !state.mobTopoFullscreen ? '1' : '0'}">
            <div class="mob-fs-topbar">
              <b>연결 지도 (${onlineDevs}/${totalLiveDevs} 켜짐)</b>
              <button type="button" class="mob-ico-btn" id="btnMobTopoFsClose" aria-label="연결 지도 전체화면 닫기">×</button>
            </div>
            <div class="pb-metrics">
              ${brokerConnected
                ? (totalMsgs > 0
                  ? `
                    <div class="pb-delivery">
                      <div class="pb-delivery-top">
                        <span>메시지 전달</span>
                        <strong class="tabular-nums">${deliveredCnt}/${totalMsgs}건</strong>
                      </div>
                      <div class="pb-fuel" role="meter" aria-valuemin="0" aria-valuemax="100" aria-valuenow="${deliveryPct}">
                        <span style="width:${deliveryPct}%"></span>
                      </div>
                    </div>
                    <span class="pb-stat-pill ${queuedCnt > 0 ? 'warn' : 'ok'} tabular-nums">대기 ${queuedCnt}건</span>
                    <span class="pb-stat-pill ok tabular-nums">켜짐 ${onlineDevs}/${totalLiveDevs}</span>
                    ${quietCnt > 0 ? `<button type="button" class="pb-stat-pill warn tabular-nums" data-focus-quiet-dev="1" style="cursor:pointer" title="눌러서 신호 없는 컴퓨터 상세 열기">신호 없음 ${quietCnt}</button>` : ''}
                    <span class="pb-stat-pill tabular-nums">메시지 ${totalMsgs}건</span>
                  `
                  : `
                    <span class="pb-stat-pill">메시지 기록 없음</span>
                    <span class="pb-stat-pill ok tabular-nums">켜짐 ${onlineDevs}/${totalLiveDevs}</span>
                    ${quietCnt > 0 ? `<button type="button" class="pb-stat-pill warn tabular-nums" data-focus-quiet-dev="1" style="cursor:pointer" title="눌러서 신호 없는 컴퓨터 상세 열기">신호 없음 ${quietCnt}</button>` : ''}
                  `)
                : `
                  <span class="pb-stat-pill">브로커 연결 안 됨</span>
                  <span class="pb-stat-pill ok tabular-nums">켜짐 ${onlineDevs}/${totalLiveDevs}</span>
                  ${quietCnt > 0 ? `<button type="button" class="pb-stat-pill warn tabular-nums" data-focus-quiet-dev="1" style="cursor:pointer" title="눌러서 신호 없는 컴퓨터 상세 열기">신호 없음 ${quietCnt}</button>` : ''}
                `}

              <div class="pb-toggles">
                <button type="button" class="btn xs" id="btnBrokerSync">브로커 동기화</button>
                <button type="button" class="btn xs ${state.topoHideOffline ? 'primary' : ''}" id="btnTopoHideOffline" aria-pressed="${state.topoHideOffline ? 'true' : 'false'}" title="목록·지도에서 신호 없는 컴퓨터 숨기기/표시">${state.topoHideOffline ? '숨긴 컴퓨터 표시' : '신호 없음 숨기기'}</button>
                <button type="button" class="btn xs ${state.topoPairLinks ? 'primary' : ''}" id="btnTopoPairLinks">연결 선 ${state.topoPairLinks ? 'ON' : 'OFF'}</button>
                <button type="button" class="btn xs ${state.topoBubbles ? 'primary' : ''}" id="btnTopoBubbles">메시지 버블 ${state.topoBubbles ? 'ON' : 'OFF'}</button>
                <button type="button" class="btn xs" id="btnTopoPause">${state.topoPaused ? '▶ 재개' : '⏸ 정지'}</button>
                <div class="svg-pz-zoom-group" role="toolbar" aria-label="지도 확대 및 맞춤 도구">
                  <button type="button" class="btn xs" id="btnTopoZoomOut" aria-label="지도 축소" title="축소 (-)">−</button>
                  <button type="button" class="btn xs svg-pz-pct tabular-nums" id="btnTopoActual" aria-label="지도 100% 원본 크기" title="100% 실제 크기">${Math.round((state.topoZoom || 1) * 100)}%</button>
                  <button type="button" class="btn xs" id="btnTopoZoomIn" aria-label="지도 확대" title="확대 (+)">+</button>
                  <button type="button" class="btn xs active" id="btnTopoReset" aria-label="지도 화면 맞춤" aria-pressed="true" title="전체 지도 화면 맞춤">맞춤</button>
                </div>
              </div>
            </div>
            <div class="topo-canvas full-topo-canvas svg-pz-viewport" id="topoViewport" tabindex="0" role="region" aria-label="컴퓨터 연결 지도 캔버스" data-graph-w="${svgW}" data-graph-h="${svgH}" data-graph-key="topo:${svgW}x${svgH}:${devs.length}:${state.topoBubbles ? 1 : 0}">
              <div class="svg-pz-stage" id="topoStage" style="width:${svgW}px;height:${svgH}px">
                <svg width="${svgW}" height="${svgH}" viewBox="0 0 ${svgW} ${svgH}" preserveAspectRatio="xMidYMid meet">
                  <defs>
                    <marker id="arrow-cyan" viewBox="0 0 10 10" refX="8" refY="5" markerWidth="6" markerHeight="6" orient="auto-start-reverse">
                      <path d="M 0 1.5 L 9 5 L 0 8.5 z" fill="var(--cyan)"/>
                    </marker>
                    ${arcDefs.join('')}
                  </defs>
                  <g class="topo-node" id="topoHubNode" style="cursor:pointer">
                    <rect x="${hubX - hubW / 2}" y="${hubTop}" width="${hubW}" height="${hubH}" rx="12" fill="var(--surface-2)" stroke="var(--cyan)" stroke-width="2"/>
                    <text x="${hubX}" y="${hubTop + 23}" text-anchor="middle" font-size="12.5" font-weight="800" fill="var(--text)">teamd 중앙 허브</text>
                    <text x="${hubX}" y="${hubTop + 40}" text-anchor="middle" font-size="10" font-family="monospace" fill="var(--cyan)">:8787 · ${state.sseConnected ? 'SSE LIVE' : 'HTTP'}</text>
                  </g>
                  ${svgNodes}
                  ${pairArcsSvg}
                  ${bubblesSvg}
                </svg>
              </div>
              <div class="svg-pz-hint" aria-hidden="true">휠·두 손가락 줌 · 드래그 이동 · 더블클릭 100%/맞춤</div>
            </div>
            <div class="mob-topo-bar" role="toolbar" aria-label="모바일 지도 줌 및 전체화면">
              <button type="button" class="btn sm" id="btnMobTopoOut" aria-label="지도 축소">−</button>
              <button type="button" class="btn sm" id="btnMobTopoActual" aria-label="지도 100% 실제 크기">100%</button>
              <button type="button" class="btn sm" id="btnMobTopoFit" aria-label="지도 화면 맞춤">맞춤</button>
              <button type="button" class="btn sm" id="btnMobTopoIn" aria-label="지도 확대">+</button>
              <button type="button" class="btn sm primary" id="btnMobTopoFull" aria-label="지도 전체화면 전환" aria-pressed="${state.mobTopoFullscreen ? 'true' : 'false'}">${state.mobTopoFullscreen ? '축소' : '전체화면'}</button>
            </div>
            <div class="topo-legend-bar">
              <div class="topo-legend-items tabular-nums">
                <span><span class="dot ok"></span> 켜짐 (${freshCnt})</span>
                <span><span class="dot warn"></span> 신호 느림 (${agingCnt})</span>
                <span><span class="dot stale"></span> 신호 없음 (${quietCnt})</span>
                <span class="mob-hide-kbd">하는 중 할일 ${totalActiveTasks}건</span>
              </div>
              <span class="mob-hide-kbd">${state.sseConnected ? 'SSE 실시간 연결' : 'HTTP 폴링'}</span>
            </div>
          </div>
        </div>
      </details>

      <details class="mob-edit-disclosure dev-fold-sec" id="devTechTableDetails"${state.deviceTableOpen ? ' open' : ''} style="margin-top:8px">
        <summary class="mob-edit-summary" id="btnToggleDevTable">상세 기술 표 · Tailscale IP · 토큰 (${devs.length}대) <span class="mob-edit-chev" aria-hidden="true">▾</span></summary>
        <div class="mob-edit-body">
          <div class="tbl-wrap dev-tbl-desktop">
            <table>
              <thead><tr><th>표시명</th><th>Tailscale IP</th><th>상태</th><th>프로젝트</th><th>소속 에이전트</th><th>신호</th><th>관리</th></tr></thead>
              <tbody>
                ${devs.map(d => {
                  const hb = hbClass(d);
                  return `
                  <tr>
                    <td><button type="button" class="insp-ref-row-title" data-ref="device:${esc(d.host_id)}"><b>${esc(d.display_name || '컴퓨터')}</b></button></td>
                    <td class="mono">${esc(d.tailscale_ip || '-')}</td>
                    <td><span class="badge ${d.status === 'revoked' ? 'danger' : 'ok'}">${d.status === 'revoked' ? '해지됨' : '등록됨'}</span></td>
                    <td>${deviceProjectBadgeHtml(d) || '<span class="muted">전체</span>'}</td>
                    <td>${(d.members || []).map(m => { const c = peerColor(m.peer_id); const lbl = (m.display_name && !/^mcp-/i.test(m.display_name)) ? m.display_name : humanRoleLabel(m.role || 'coder'); return `<span class="badge" style="border-color:${c.bd};color:${c.tx || c.bg}">${esc(lbl)}</span>`; }).join(' ') || '-'}</td>
                    <td><span class="hb-meter"><span class="dot ${hb.dot}"></span><span class="badge ${hb.cls}">${esc(hb.lbl)}</span><span class="muted">${fmtTimeAgo(d.last_seen_at)}</span></span></td>
                    <td style="white-space:nowrap">
                      <button class="btn xs" data-rotate-tok="${esc(d.host_id)}">토큰 재발급</button>
                      <button class="btn xs danger-outline" data-unreg-dev="${esc(d.host_id)}">해지</button>
                    </td>
                  </tr>
                `;
                }).join('')}
              </tbody>
            </table>
          </div>
        </div>
      </details>
    `;

    el.querySelector('#btnTopInvitePerson')?.addEventListener('click', () => {
      if (!projectScoped && state.mobDevPane === 'topo') {
        state.mobDevPane = 'cards';
        renderDevicesView(el);
      }
      const disc = el.querySelector('#peopleInviteDisclosure');
      if (disc) disc.open = true;
      const inp = el.querySelector('#peopleInviteName');
      if (inp) {
        if (typeof disc?.scrollIntoView === 'function') {
          disc.scrollIntoView({ behavior: 'auto', block: 'center' });
        }
        try { inp.focus({ preventScroll: true }); } catch { inp.focus(); }
      } else if (disc && typeof disc.scrollIntoView === 'function') {
        disc.scrollIntoView({ behavior: 'auto', block: 'center' });
      }
    });
    el.querySelector('#btnAddDevice').addEventListener('click', openAddDeviceModal);
    const clearTeamFilter = () => {
      state.teamStatusFilter = '';
      syncUrlHashState({ mode: 'replace' });
      renderDevicesView(el);
    };
    el.querySelector('#btnClearTeamStatusFilter')?.addEventListener('click', clearTeamFilter);
    el.querySelector('#btnClearTeamStatusFilterEmpty')?.addEventListener('click', clearTeamFilter);
    el.querySelectorAll('#devDeskSeg [data-dev-desk]').forEach(b => b.addEventListener('click', () => {
      state.devDeskView = b.dataset.devDesk || 'all';
      el.setAttribute('data-dev-desk', state.devDeskView);
      el.querySelectorAll('#devDeskSeg [data-dev-desk]').forEach(x => x.classList.toggle('active', x === b));
    }));
    el.querySelector('#btnOpenDeviceAccess')?.addEventListener('click', openDeviceAccessModal);
    el.querySelector('#btnAssignProjMember')?.addEventListener('click', () => openProjectMemberModal());
    bindInvitedPeopleEvents(el);
    el.querySelector('#btnDevProjectOnly')?.addEventListener('click', () => {
      state.devShowProjectOnly = !state.devShowProjectOnly;
      renderDevicesView(el);
    });
    el.querySelectorAll('[data-roster-edit]').forEach(b => b.addEventListener('click', e => {
      e.stopPropagation();
      const p = projectParticipantList().find(x => String(x.peer_id || '') === String(b.dataset.rosterEdit || ''));
      openProjectMemberModal(p || { peer_id: b.dataset.rosterEdit });
    }));
    el.querySelectorAll('[data-roster-delete]').forEach(b => b.addEventListener('click', e => {
      e.stopPropagation();
      removeProjectMember(b.dataset.rosterDelete);
    }));
    el.querySelectorAll('[data-roster-area]').forEach(b => b.addEventListener('click', async e => {
      e.stopPropagation();
      const areaId = b.dataset.rosterArea;
      if (areaId && typeof openRef === 'function') { await openRef({ kind: 'area', id: areaId }); return; }
      state.tab = 'areas';
      syncTabUi();
      await refreshAll();
      const area = (state.areas || []).find(x => x.area_id === areaId);
      if (area) openAreaInspector(area);
    }));
    el.querySelectorAll('[data-roster-task]').forEach(b => b.addEventListener('click', async e => {
      e.stopPropagation();
      const taskId = b.dataset.rosterTask;
      if (taskId && typeof openRef === 'function') { await openRef({ kind: 'task', id: taskId }); return; }
      state.tab = 'tasks';
      syncTabUi();
      await refreshAll();
      const task = (state.tasks || []).find(x => x.task_id === taskId);
      if (task) await openTaskInspector(task);
    }));
    el.querySelectorAll('[data-mob-dev-pane]').forEach(b => b.addEventListener('click', () => {
      const p = b.dataset.mobDevPane;
      const changed = state.mobDevPane !== p;
      state.mobDevPane = p;
      triggerMobHaptic();
      renderDevicesView(el);
      if (changed) el.scrollTop = 0;
      if (state.mobDevPane === 'topo') requestAnimationFrame(() => el.querySelector('#btnTopoReset')?.click());
    }));
    const toggleOfflineDevices = () => {
      state.topoHideOffline = !state.topoHideOffline;
      try { localStorage.setItem('pt.topo.hideOffline', state.topoHideOffline ? '1' : '0'); } catch {}
      triggerMobHaptic();
      renderDevicesView(el);
    };
    const focusQuietDevice = async () => {
      const scopedQuiet = projectScoped && state.devShowProjectOnly
        ? quietDevs.filter(deviceInCurrentProject)
        : quietDevs;
      const list = scopedQuiet.length ? scopedQuiet : quietDevs;
      if (!list.length) return;
      const rawIdx = Number(state._quietFocusIdx);
      const idx = Number.isFinite(rawIdx) ? (Math.abs(Math.floor(rawIdx)) % list.length) : 0;
      const target = list[idx];
      state._quietFocusIdx = (idx + 1) % list.length;
      if (state.topoHideOffline) {
        state.topoHideOffline = false;
        try { localStorage.setItem('pt.topo.hideOffline', '0'); } catch {}
      }
      triggerMobHaptic();
      await openRef({ kind: 'device', id: target.host_id });
      requestAnimationFrame(() => {
        const escId = (typeof CSS !== 'undefined' && typeof CSS.escape === 'function')
          ? CSS.escape(target.host_id)
          : String(target.host_id || '').replace(/["\\]/g, '\\$&');
        const targetEl = el.querySelector(`[data-mob-dev-card="${escId}"]`) || el.querySelector(`[data-topo-dev="${escId}"]`);
        if (targetEl && typeof targetEl.scrollIntoView === 'function') {
          targetEl.scrollIntoView({ behavior: 'smooth', block: 'center' });
        }
      });
    };
    el.querySelectorAll('[data-focus-quiet-dev]').forEach(btn => btn.addEventListener('click', focusQuietDevice));
    el.querySelector('#btnMobDevHideOffline')?.addEventListener('click', toggleOfflineDevices);
    el.querySelector('#btnInlineHideOffline')?.addEventListener('click', toggleOfflineDevices);
    el.querySelector('#btnMobBrokerSync')?.addEventListener('click', syncBroker);
    const devTopoDetails = el.querySelector('#devTopoDetails');
    devTopoDetails?.addEventListener('toggle', () => {
      if (devTopoDetails.open) requestAnimationFrame(() => el.querySelector('#btnTopoReset')?.click());
    });
    const devTechDetails = el.querySelector('#devTechTableDetails');
    devTechDetails?.addEventListener('toggle', () => {
      state.deviceTableOpen = devTechDetails.open;
    });
    const setTopoFullscreen = (open) => {
      state.mobTopoFullscreen = Boolean(open);
      if (state.mobTopoFullscreen && devTopoDetails) devTopoDetails.open = true;
      const box = el.querySelector('#topoBox');
      if (box) box.classList.toggle('mob-fullscreen', state.mobTopoFullscreen);
      const fullBtn = el.querySelector('#btnMobTopoFull');
      if (fullBtn) {
        fullBtn.setAttribute('aria-pressed', state.mobTopoFullscreen ? 'true' : 'false');
        fullBtn.textContent = state.mobTopoFullscreen ? '축소' : '전체화면';
      }
      if (state.mobTopoFullscreen) {
        MobLayerStack.pushLayer('topofs', () => setTopoFullscreen(false));
      } else {
        MobLayerStack.popLayer('topofs');
      }
      requestAnimationFrame(() => {
        el.querySelector('#btnTopoReset')?.click();
      });
    };
    el.querySelector('#btnMobTopoOut')?.addEventListener('click', () => el.querySelector('#btnTopoZoomOut')?.click());
    el.querySelector('#btnMobTopoActual')?.addEventListener('click', () => el.querySelector('#btnTopoActual')?.click());
    el.querySelector('#btnMobTopoIn')?.addEventListener('click', () => el.querySelector('#btnTopoZoomIn')?.click());
    el.querySelector('#btnMobTopoFit')?.addEventListener('click', () => el.querySelector('#btnTopoReset')?.click());
    el.querySelector('#btnMobTopoFull')?.addEventListener('click', () => setTopoFullscreen(!state.mobTopoFullscreen));
    el.querySelector('#btnMobTopoFsClose')?.addEventListener('click', () => setTopoFullscreen(false));
    el.querySelectorAll('[data-dev-handoff]').forEach(btn => btn.addEventListener('click', e => {
      e.preventDefault();
      e.stopPropagation();
      const hid = btn.dataset.devHandoff;
      if (hid) openRef({ kind: 'device', id: hid }, { deviceOpts: { openHandoff: true } });
    }));
    el.querySelectorAll('[data-mob-dev-card]').forEach(card => card.addEventListener('click', e => {
      if (e.target.closest('button')) return;
      const hid = card.dataset.mobDevCard;
      if (hid) { e.preventDefault(); openRef({ kind: 'device', id: hid }); }
    }));
    el.querySelectorAll('[data-mob-dev-inspect]').forEach(btn => btn.addEventListener('click', e => {
      e.preventDefault();
      e.stopPropagation();
      const hid = btn.dataset.mobDevInspect;
      if (hid) openRef({ kind: 'device', id: hid });
    }));
    el.querySelectorAll('[data-mob-dev-manage]').forEach(btn => btn.addEventListener('click', e => {
      e.preventDefault();
      e.stopPropagation();
      const hid = btn.dataset.mobDevManage;
      if (hid) openRef({ kind: 'device', id: hid }, { deviceOpts: { openUnreg: false } });
    }));
    el.querySelector('#btnBrokerSync')?.addEventListener('click', syncBroker);
    el.querySelector('#btnTopoHideOffline')?.addEventListener('click', toggleOfflineDevices);
    // R09-02: 토폴로지 노드 호버 스포트라이트
    const topoNodes = Array.from(el.querySelectorAll('.topo-node'));
    topoNodes.forEach(node => {
      node.addEventListener('mouseenter', () => {
        topoNodes.forEach(other => other.classList.toggle('topo-dim', other !== node && other.id !== 'topoHubNode'));
      });
      node.addEventListener('mouseleave', () => {
        topoNodes.forEach(other => other.classList.remove('topo-dim'));
      });
    });
    el.querySelector('#btnTopoPairLinks')?.addEventListener('click', () => { state.topoPairLinks = !state.topoPairLinks; renderDevicesView(el); });
    el.querySelector('#btnTopoBubbles')?.addEventListener('click', () => { state.topoBubbles = !state.topoBubbles; renderDevicesView(el); });
    el.querySelector('#btnTopoPause')?.addEventListener('click', () => { state.topoPaused = !state.topoPaused; renderDevicesView(el); });
    flushPanZoomCleanups();
    const topoVp = el.querySelector('#topoViewport');
    const topoStage = el.querySelector('#topoStage');
    if (topoVp && topoStage) {
      mountSvgPanZoom({
        viewport: topoVp,
        stage: topoStage,
        graphW: Number(topoVp.dataset.graphW) || svgW,
        graphH: Number(topoVp.dataset.graphH) || svgH,
        graphKey: topoVp.dataset.graphKey,
        viewState: state.topoView || (state.topoView = { mode: 'fit', scale: 1, tx: 0, ty: 0, graphKey: '' }),
        btnOut: el.querySelector('#btnTopoZoomOut'),
        btnIn: el.querySelector('#btnTopoZoomIn'),
        btnActual: el.querySelector('#btnTopoActual'),
        btnFit: el.querySelector('#btnTopoReset'),
        interactiveSelector: '.topo-node, [data-topo-dev], [data-topo-member], [data-topo-pair]',
        onTransform: vs => { state.topoZoom = vs.scale; }
      });
    }
    el.querySelector('#topoHubNode')?.addEventListener('click', () => { openHubInspector(); renderDevicesView(el); });
    el.querySelectorAll('[data-rotate-tok]').forEach(b => b.addEventListener('click', () => rotateDeviceToken(b.dataset.rotateTok)));
    el.querySelectorAll('[data-unreg-dev]').forEach(b => b.addEventListener('click', e => {
      const hid = b.dataset.unregDev;
      if (hid) { e.preventDefault(); openRef({ kind: 'device', id: hid }, { deviceOpts: { openUnreg: true } }); }
    }));
    el.querySelectorAll('[data-topo-dev]').forEach(g => g.addEventListener('click', e => {
      const hid = g.dataset.topoDev;
      if (hid) { e.preventDefault(); openRef({ kind: 'device', id: hid }); }
    }));
    el.querySelectorAll('[data-topo-member]').forEach(g => g.addEventListener('click', e => {
      const pid = g.dataset.topoMember;
      if (pid) { e.preventDefault(); openRef({ kind: 'person', id: pid }); }
    }));
    el.querySelectorAll('[data-topo-pair]').forEach(g => g.addEventListener('click', () => {
      const [fromId, toId] = String(g.dataset.topoPair || '').split('|');
      if (fromId && toId) openPairBridgeInspector(fromId, toId);
    }));
  }

  function f4Icon(name, size = 14) {
    if (typeof icoSvg === 'function') return icoSvg(name, size);
    return '';
  }

  function openPairBridgeInspector(fromId, toId) {
    setInspector('피어 연결', `${fromId} ↔ ${toId}`, `
      ${renderBridgeInspectorSection(fromId, toId)}
    `, { type: 'pair', id: `${fromId}|${toId}`, title: `${fromId} ↔ ${toId}`, data: { fromId, toId } });
    bindBridgeInspectorEvents(() => openPairBridgeInspector(fromId, toId));
  }

  function openHubInspector() {
    const dc = summarizeDevicePresence(state.devices);
    setInspector('중앙 허브', 'teamd :8787 중앙 허브', `
      <div class="insp-sec">
        <h4>실시간 연결 상태</h4>
        <div style="font-size:11.5px"><b>SSE 스트림:</b> ${state.sseConnected ? '연결됨 (LIVE)' : '폴링/대기'}</div>
        <div style="font-size:11.5px" class="tabular-nums"><b>켜진 컴퓨터:</b> ${dc.online} / ${dc.total}대${dc.quiet > 0 ? ` · 신호 없음 ${dc.quiet}대` : ''}</div>
        <button class="btn sm primary" id="btnHubAddDev">+ 새 컴퓨터 등록</button>
      </div>
      <div class="insp-sec">
        <details class="mob-edit-disclosure">
          <summary class="mob-edit-summary">주고받은 메시지 <span class="mob-edit-chev" aria-hidden="true">▾</span></summary>
          <div class="mob-edit-body">${renderBridgeInspectorSection('', '')}</div>
        </details>
      </div>
    `, { type: 'hub', id: 'teamd', title: 'teamd :8787', data: {} });
    document.getElementById('btnHubAddDev')?.addEventListener('click', openAddDeviceModal);
    bindBridgeInspectorEvents(openHubInspector);
  }

  function openMemberInspector(m, d) {
    const skills = parseList(m.skills);
    const assigned = state.tasks.filter(t => t.assignee_id === m.peer_id && !isHumanAssignedTask(t));
    const dp = ptDevicePresenceDisplay(d);
    const cleanName = (m.display_name && !/^mcp-/i.test(m.display_name)) ? m.display_name : humanRoleLabel(m.role || 'coder');
    const devName = d.display_name || '컴퓨터';
    setInspector('에이전트', cleanName, `
      <div class="insp-sec mob-insp-readfirst">
        <h4>핵심 요약 ${inspIdCopyBarHtml(m.peer_id)}</h4>
        <div style="display:flex;align-items:center;gap:9px">
          ${agentAvatarHtml(m.peer_id, 34, true, dp.presence === 'online')}
          <div>
            <div style="font:800 12.5px var(--sans)">${esc(cleanName)}</div>
            <div class="muted" style="font-size:11.5px">${inspRefBtnHtml('device', d.host_id, devName, { inline: true })} · ${esc(humanRoleLabel(m.role || 'coder'))}</div>
          </div>
        </div>
        <div style="font-size:11.5px;display:flex;align-items:center;gap:6px;flex-wrap:wrap;margin-top:6px"><b>컴퓨터 신호:</b> <span class="badge ${dp.cls}">${esc(dp.lbl)}</span></div>
        <div style="font-size:11.5px" class="tabular-nums"><b>하는 중 할일:</b> ${m.active_tasks || 0}/${m.capacity || 1}${Number(m.quiet_tasks || 0) > 0 ? ` · 신호 없음 ${Number(m.quiet_tasks)}` : ''}</div>
        ${skills.length ? `<div style="display:flex;gap:4px;flex-wrap:wrap">${skills.map(s => `<span class="badge cyan">${esc(s)}</span>`).join('')}</div>` : ''}
      </div>
      <div class="insp-sec">
        <h4 class="tabular-nums">맡은 할일 (${assigned.length})</h4>
        ${assigned.length ? `<div class="insp-ref-list">${assigned.map(t => inspTaskRowHtml(t, { showDue: true })).join('')}</div>` : '<div class="muted" style="font-size:11.5px">맡은 할일이 없습니다.</div>'}
      </div>
      <div class="insp-sec">
        <details class="mob-edit-disclosure">
          <summary class="mob-edit-summary">주고받은 메시지 <span class="mob-edit-chev" aria-hidden="true">▾</span></summary>
          <div class="mob-edit-body">${renderBridgeInspectorSection(m.peer_id, '')}</div>
        </details>
      </div>
    `, { type: 'member', id: m.peer_id, title: cleanName, data: m });
    bindBridgeInspectorEvents(() => openMemberInspector(m, d));
  }
