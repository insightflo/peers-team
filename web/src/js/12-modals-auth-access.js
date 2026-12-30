
  // =========================================================
  // 액션 & 모달 (중복 제출 가드 · 멱등성 키 공용 헬퍼)
  // =========================================================
  let _modalOpenSeq = 0;
  let _modalSubmitInFlight = false;
  let _modalIdempotencyKey = '';
  let _syncGithubInFlight = false;
  const _rebaseInFlightAreas = new Set();

  function makeIdempotencyKey() {
    try {
      if (typeof crypto !== 'undefined' && typeof crypto.randomUUID === 'function') {
        return crypto.randomUUID();
      }
    } catch { /* fallback */ }
    return `idem-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 10)}`;
  }

  function idempotencyHeaders(key) {
    const k = String(key || '').trim();
    return k ? { 'X-Idempotency-Key': k } : {};
  }

  function currentModalIdempotencyKey() {
    if (!_modalIdempotencyKey) _modalIdempotencyKey = makeIdempotencyKey();
    return _modalIdempotencyKey;
  }

  async function runWithSubmitGuard(btn, fn, opts = {}) {
    const guardMap = runWithSubmitGuard._inFlight || (runWithSubmitGuard._inFlight = new WeakSet());
    const keyObj = btn && typeof btn === 'object' ? btn : null;
    if (keyObj && guardMap.has(keyObj)) return undefined;
    if (opts && typeof opts.isLocked === 'function' && opts.isLocked()) return undefined;
    if (keyObj) guardMap.add(keyObj);
    if (opts && typeof opts.setLocked === 'function') opts.setLocked(true);
    const prevDisabled = keyObj ? Boolean(keyObj.disabled) : false;
    const prevBusy = keyObj && typeof keyObj.getAttribute === 'function' ? keyObj.getAttribute('aria-busy') : null;
    const prevText = keyObj ? keyObj.textContent : '';
    const hasBusyLabel = Boolean(opts && opts.busyLabel && opts.keepLabel !== true);
    const shouldRestore = () => (typeof opts.shouldRestore === 'function' ? opts.shouldRestore() : true);
    if (keyObj) {
      keyObj.disabled = true;
      if (typeof keyObj.setAttribute === 'function') keyObj.setAttribute('aria-busy', 'true');
      if (hasBusyLabel) keyObj.textContent = String(opts.busyLabel);
    }
    try {
      return await fn();
    } finally {
      if (keyObj) guardMap.delete(keyObj);
      if (keyObj && shouldRestore() && (typeof keyObj.isConnected === 'undefined' || keyObj.isConnected)) {
        keyObj.disabled = prevDisabled;
        if (prevBusy === null) {
          if (typeof keyObj.removeAttribute === 'function') keyObj.removeAttribute('aria-busy');
        } else if (typeof keyObj.setAttribute === 'function') {
          keyObj.setAttribute('aria-busy', prevBusy);
        }
        if (hasBusyLabel) keyObj.textContent = prevText;
      }
      if (opts && typeof opts.setLocked === 'function' && shouldRestore()) opts.setLocked(false);
    }
  }

  function resolveMilestoneBroadcastPreview(milestoneId) {
    const wbsMs = (state.wbs && Array.isArray(state.wbs.milestones))
      ? state.wbs.milestones.find(m => String(m.milestone_id) === String(milestoneId))
      : null;
    const ovMs = (state.overview && Array.isArray(state.overview.milestones))
      ? state.overview.milestones.find(m => String(m.milestone_id) === String(milestoneId))
      : null;
    const ms = wbsMs || ovMs || { milestone_id: milestoneId, title: '목표' };
    const title = String(ms.title || '목표').trim();
    const prog = readHubProgress(ms);
    const remaining = Math.max(0, Number(prog.total || 0) - Number(prog.done || 0));
    const dueTxt = ms.due_at ? fmtDate(ms.due_at) : '마감 없음';
    const criteria = String(ms.goal_criteria || '').trim();
    const scopePid = String(ms.project_id || activeProjectIdFallback() || '').trim();
    const activeDevices = (state.devices || []).filter(d => d && !isDeviceRevoked(d));
    const recipientNames = [];
    const seenNames = new Set();
    activeDevices.forEach(d => {
      const raw = String(d.display_name || d.host_id || '').trim();
      const label = (!raw || /^mcp-[a-f0-9-]+$/i.test(raw)) ? '컴퓨터' : raw;
      if (!seenNames.has(label)) {
        seenNames.add(label);
        recipientNames.push(label);
      }
    });
    const activeHumans = typeof getActiveHumanPeople === 'function' ? getActiveHumanPeople(scopePid) : [];
    const msgLines = [
      `[목표 공지] ${title}`,
      `마감: ${dueTxt} · 남은 할일 ${remaining}개 (끝남 ${prog.done || 0}/${prog.total || 0})`
    ];
    if (criteria) msgLines.push(`완료 기준: ${criteria}`);
    return {
      title,
      recipientNames,
      recipientCount: activeDevices.length,
      humanCount: activeHumans.length,
      messageText: msgLines.join('\n')
    };
  }

  async function broadcastMilestone(milestoneId, opts = {}) {
    if (!milestoneId) return;
    if (opts && opts.skipConfirm) {
      const r = await api(`/api/milestones/${encodeURIComponent(milestoneId)}/broadcast`, {
        method: 'POST',
        headers: idempotencyHeaders(makeIdempotencyKey()),
        body: '{}'
      });
      toast(`목표 공지를 보냈어요 (${r.notified_count || 0}명)`, 'ok');
      await refreshAll();
      return r;
    }
    const preview = resolveMilestoneBroadcastPreview(milestoneId);
    const recipientHtml = preview.recipientNames.length
      ? preview.recipientNames.map(nm => `<span class="badge">${esc(nm)}</span>`).join('')
      : '<span class="muted">지금 연결된 컴퓨터가 없어요</span>';
    const recipientMeta = preview.recipientCount > 0
      ? `컴퓨터 ${preview.recipientCount}대${preview.humanCount > 0 ? ` · 사람 ${preview.humanCount}명` : ''}`
      : '연결된 컴퓨터 없음';
    const bodyHtml = `
      <div class="pt-bcast-preview">
        <div class="pt-bcast-sec">
          <div class="pt-bcast-label">받는 쪽 (${esc(recipientMeta)})</div>
          <div class="pt-bcast-recipients">${recipientHtml}</div>
        </div>
        <div class="pt-bcast-sec">
          <div class="pt-bcast-label">보낼 글</div>
          <pre class="pt-bcast-msg">${esc(preview.messageText)}</pre>
        </div>
        <div id="bcastInlineErr" class="pt-modal-inline-err" role="alert" hidden></div>
      </div>
    `;
    openModal('팀 공지 보내기', bodyHtml, async () => {
      const errEl = document.getElementById('bcastInlineErr');
      if (errEl) { errEl.hidden = true; errEl.textContent = ''; }
      try {
        const r = await api(`/api/milestones/${encodeURIComponent(milestoneId)}/broadcast`, {
          method: 'POST',
          headers: idempotencyHeaders(currentModalIdempotencyKey()),
          body: '{}'
        });
        closeModal(true);
        toast(`목표 공지를 보냈어요 (${r.notified_count || 0}명)`, 'ok');
        await refreshAll();
      } catch (err) {
        if (errEl) {
          errEl.textContent = err && err.message ? err.message : '공지를 보내지 못했어요.';
          errEl.hidden = false;
        } else {
          toast(err.message, 'err');
        }
      }
    }, false, null, { submitBusyLabel: '보내는 중…' });
    const submitBtn = document.getElementById('btnSubmitModal');
    if (submitBtn) submitBtn.textContent = '팀 공지 보내기';
  }

  async function syncGithub() {
    if (_syncGithubInFlight) return;
    const pid = activeProjectIdFallback();
    if (!pid) return toast('프로젝트를 선택하세요.', 'err');
    _syncGithubInFlight = true;
    try {
      const r = await api(`/api/projects/${encodeURIComponent(pid)}/sync-github`, {
        method: 'POST',
        headers: idempotencyHeaders(makeIdempotencyKey()),
        body: '{}'
      });
      const errCount = Array.isArray(r?.errors) ? r.errors.length : 0;
      const syncErr = r?.sync_error ? String(r.sync_error).trim() : '';
      if (r?.ok === false || syncErr) {
        const detail = syncErr || (errCount > 0 ? `오류 ${errCount}건` : '알 수 없는 오류');
        toast(`GitHub 동기화 실패: ${detail}`, 'err');
      } else {
        toast(`GitHub 동기화 완료 (${r?.synced_areas || 0}개 영역)`, 'ok');
      }
      await refreshAll();
    } catch (err) { toast(err.message, 'err'); }
    finally { _syncGithubInFlight = false; }
  }

  async function createRebaseTask(areaId, areaName) {
    if (_rebaseInFlightAreas.has(areaId)) return;
    const pid = activeProjectIdFallback();
    const mid = state.milestoneId || state.overview?.milestones?.[0]?.milestone_id || '';
    _rebaseInFlightAreas.add(areaId);
    try {
      await api('/api/tasks', {
        method: 'POST',
        headers: idempotencyHeaders(makeIdempotencyKey()),
        body: JSON.stringify({
          project_id: pid, milestone_id: mid || undefined, area_id: areaId,
          title: `[rebase] ${areaName} 브랜치 최신화`, priority: 'P1'
        })
      });
      toast('리베이스 할일이 추가됐어요.', 'ok');
      await refreshAll();
    } catch (err) { toast(err.message, 'err'); }
    finally { _rebaseInFlightAreas.delete(areaId); }
  }

  async function rotateDeviceToken(hostId) {
    try {
      const r = await api(`/api/devices/${encodeURIComponent(hostId)}/rotate-token`, { method: 'POST', body: '{}' });
      showTokenModal(hostId, r.token);
      await refreshAll();
    } catch (err) { toast(err.message, 'err'); }
  }

  async function unregisterDevice(hostId, purge = true) {
    try {
      const q = purge ? '?purge=1' : '';
      await api(`/api/devices/${encodeURIComponent(hostId)}${q}`, { method: 'DELETE' });
      toast(purge ? `컴퓨터 '${hostId}' 등록 해지 및 삭제 완료` : `컴퓨터 '${hostId}' 토큰 폐기 및 해지 완료`, 'ok');
      state.selected = null;
      await refreshAll();
      if (!purge) {
        const updated = state.devices.find(x => x.host_id === hostId);
        if (updated) openDeviceInspector(updated);
      }
    } catch (err) { toast(err.message, 'err'); }
  }

  async function syncBroker() {
    const btn = document.getElementById('btnBrokerSync');
    const syncKey = (btn && btn.dataset && btn.dataset.idemKey) || makeIdempotencyKey();
    if (btn && btn.dataset) btn.dataset.idemKey = syncKey;
    await runWithSubmitGuard(btn, async () => {
      try {
        const r = await api('/api/broker/sync', {
          method: 'POST',
          headers: idempotencyHeaders(syncKey),
          body: '{}'
        });
        if (btn && btn.dataset) delete btn.dataset.idemKey;
        toast(`브로커 동기화 완료 (컴퓨터 ${r.hosts_synced ?? 0} · 팀원 ${r.members_synced ?? 0} · 총 ${r.total_peers ?? 0}명)`, 'ok');
        await refreshAll();
      } catch (err) {
        toast(err.message, 'err');
      }
    }, { busyLabel: '동기화 중…' });
  }

  function openModal(title, bodyHtml, onSubmit, showArchiveBtn = false, onArchive = null, opts = {}) {
    if (typeof state._modalBeforeClose === 'function') {
      let allow = true;
      try { allow = state._modalBeforeClose() !== false; } catch { allow = true; }
      if (!allow) return;
    }
    if (typeof state._modalCleanup === 'function') {
      try { state._modalCleanup(); } catch {}
    }
    state._modalCleanup = null;
    state._modalBeforeClose = null;
    _modalOpenSeq += 1;
    const openSeq = _modalOpenSeq;
    _modalSubmitInFlight = false;
    _modalIdempotencyKey = makeIdempotencyKey();
    state._prevModalFocus = document.activeElement;
    const card = document.querySelector('#modalBackdrop .modal-card');
    if (card) card.classList.toggle('modal-wide', Boolean(opts && opts.wide));
    document.getElementById('modalTitle').textContent = title;
    document.getElementById('modalBody').innerHTML = bodyHtml;
    const submitBtn = document.getElementById('btnSubmitModal');
    const cancelBtn = document.getElementById('btnCancelModal');
    if (submitBtn) {
      submitBtn.hidden = false;
      submitBtn.disabled = false;
      submitBtn.removeAttribute('aria-busy');
      submitBtn.textContent = '저장';
      submitBtn.classList.remove('danger');
      submitBtn.classList.add('primary');
    }
    if (cancelBtn) cancelBtn.textContent = '취소';
    const busyLabel = (opts && opts.submitBusyLabel !== undefined) ? opts.submitBusyLabel : '저장하는 중…';
    state.modalOnSubmit = typeof onSubmit === 'function'
      ? async () => {
          if (_modalSubmitInFlight) return undefined;
          return runWithSubmitGuard(submitBtn, onSubmit, {
            busyLabel,
            keepLabel: busyLabel === '',
            isLocked: () => _modalSubmitInFlight,
            setLocked: v => { _modalSubmitInFlight = v; },
            shouldRestore: () => _modalOpenSeq === openSeq,
          });
        }
      : null;
    const foot = document.getElementById('modalFoot');
    const oldArch = foot.querySelector('#btnModalArchive');
    if (oldArch) oldArch.remove();
    if (showArchiveBtn && onArchive) {
      const b = document.createElement('button');
      b.type = 'button';
      b.id = 'btnModalArchive';
      b.className = 'btn sm danger';
      b.style.marginRight = 'auto';
      b.textContent = '프로젝트 보관';
      b.addEventListener('click', () => {
        runWithSubmitGuard(b, onArchive, {
          busyLabel: '보관하는 중…',
          shouldRestore: () => _modalOpenSeq === openSeq,
        });
      });
      foot.prepend(b);
    }
    document.getElementById('modalBackdrop').hidden = false;
    // R03-08: URL/브랜치/토큰/ID 입력 필드 모바일 자동 대문자/맞춤법 비활성화
    document.querySelectorAll('#modalBody input[type="text"], #modalBody input:not([type]), #modalBody input[type="url"]').forEach(inp => {
      const hint = `${inp.id || ''} ${inp.name || ''} ${inp.placeholder || ''}`.toLowerCase();
      if (/(url|http|branch|repo|token|host|id|slug|glob|path)/.test(hint)) {
        inp.setAttribute('autocapitalize', 'off');
        inp.setAttribute('autocorrect', 'off');
        inp.setAttribute('spellcheck', 'false');
        if (/(url|http)/.test(hint) && !inp.getAttribute('inputmode')) inp.setAttribute('inputmode', 'url');
      }
    });
    document.body.classList.add('w4-modal-open');
    const modalRoot = document.getElementById('modalBackdrop');
    if (modalRoot && !modalRoot._w4TrapBound) {
      modalRoot._w4TrapBound = true;
      modalRoot.addEventListener('keydown', ev => {
        if (ev.key !== 'Tab' || modalRoot.hidden) return;
        const focusables = [...modalRoot.querySelectorAll('a[href],button:not([disabled]):not([hidden]),input:not([disabled]):not([hidden]),select:not([disabled]):not([hidden]),textarea:not([disabled]):not([hidden]),[tabindex]:not([tabindex="-1"])')].filter(n => n.offsetParent !== null);
        if (!focusables.length) return;
        const first = focusables[0], last = focusables[focusables.length - 1];
        if (ev.shiftKey && document.activeElement === first) { ev.preventDefault(); last.focus(); }
        else if (!ev.shiftKey && document.activeElement === last) { ev.preventDefault(); first.focus(); }
      });
    }
    MobLayerStack.pushLayer('modal', () => closeModal(false));
    requestAnimationFrame(() => {
      const first = document.querySelector('#modalBackdrop input:not([hidden]):not([disabled]), #modalBackdrop textarea:not([hidden]):not([disabled]), #modalBackdrop button:not([hidden]):not([disabled])');
      if (first) try { first.focus(); } catch {}
    });
  }

  function closeModal(force = false) {
    if (!force && typeof state._modalBeforeClose === 'function') {
      let allow = true;
      try { allow = state._modalBeforeClose() !== false; } catch { allow = true; }
      if (!allow) return false;
    }
    if (typeof state._modalCleanup === 'function') {
      try { state._modalCleanup(); } catch {}
    }
    state._modalCleanup = null;
    state._modalBeforeClose = null;
    const card = document.querySelector('#modalBackdrop .modal-card');
    if (card) { card.classList.remove('modal-wide', 'mob-dragging'); card.style.transform = ''; }
    document.getElementById('modalBackdrop').hidden = true;
    document.body.classList.remove('w4-modal-open');
    MobLayerStack.popLayer('modal');
    _modalSubmitInFlight = false;
    _modalIdempotencyKey = '';
    const submitBtn = document.getElementById('btnSubmitModal');
    if (submitBtn) {
      submitBtn.disabled = false;
      submitBtn.removeAttribute('aria-busy');
    }
    state.modalOnSubmit = null;
    const prev = state._prevModalFocus;
    state._prevModalFocus = null;
    if (prev && typeof prev.focus === 'function' && document.contains(prev)) {
      prev.focus();
    }
    return true;
  }

  function openProjectModal(proj) {
    const isEdit = Boolean(proj);
    const PROJ_PRESETS = {
      monorepo: {
        label: '모노레포 팀 프로젝트',
        sub: '멀티 패키지 · Squash · 커밋 늦음 20',
        branch: 'main',
        env: 'staging',
        merge: 'squash',
        drift: 20,
        desc: '멀티 에이전트가 영역(Area) 경계별로 병렬 개발·검증하는 모노레포 팀 워크스페이스'
      },
      webapp: {
        label: '웹 + API 서비스',
        sub: '프론트/백엔드 분리 · Production',
        branch: 'main',
        env: 'production',
        merge: 'squash',
        drift: 15,
        desc: '웹 UI와 API 서버를 분리해 스키마·보안 변경 시 결정 승인 흐름을 유지하는 서비스 프로젝트'
      },
      'solo-auto': {
        label: '1인 자동화 스크립트',
        sub: '로컬 우선 · Rebase · 경량 운영',
        branch: 'main',
        env: 'local',
        merge: 'rebase',
        drift: 30,
        desc: '1인 개발 환경에서 AI 에이전트로 자동화·스크립트 작업을 빠르게 반복하는 프로젝트'
      }
    };
    const repoOwners = Array.from(new Set(
      (state.projects || [])
        .map(p => String(p.repo || '').split('/')[0].trim())
        .filter(o => o && /^[A-Za-z0-9._-]+$/.test(o) && o !== 'local')
    ));
    function deriveLocalRepoSlug(name, explicitPid) {
      const rawBase = String(explicitPid || name || '').trim().toLowerCase();
      let slug = rawBase.replace(/[^a-z0-9._-]+/g, '-').replace(/^-+|-+$/g, '').replace(/\.{2,}/g, '.');
      if (!slug || slug === '.' || slug === '..') {
        slug = `project-${Date.now().toString(36)}`;
      }
      return `local/${slug}`;
    }
    openModal(isEdit ? `프로젝트 기본정보 수정 (${proj.project_id})` : '새 프로젝트 만들기', `
      <div class="field-grid">
        <div class="f-group full"><label for="mpName">이름</label><input id="mpName" required aria-required="true" value="${esc(proj?.name || '')}" placeholder="예: 새 서비스"></div>
        <div class="f-group full"><label for="mpRepo">저장소 선택/입력</label>
          <input id="mpRepo" ${isEdit ? 'required aria-required="true"' : ''} list="mpRepoSuggestions" value="${esc(proj?.repo || '')}" placeholder="owner/repo (비워 두면 자동 생성)" aria-describedby="mpRepoHint" autocomplete="off">
          <datalist id="mpRepoSuggestions">${repoOwners.map(o => `<option value="${esc(o)}/"></option>`).join('')}</datalist>
          <span id="mpRepoHint" class="muted" style="font-size:11px">${isEdit ? 'GitHub 저장소 주소(owner/repo) 형식입니다.' : '비워 두고 이름만 입력해 Enter를 눌러도 바로 만들어져요.'}</span>
        </div>
      </div>
      <details class="onb-adv"${isEdit ? ' open' : ''} style="margin-top:10px">
        <summary>관리 설정 (선택)</summary>
        ${!isEdit ? `
          <div class="proj-presets" role="region" aria-label="빠른 시작 프리셋" style="margin-top:8px">
            <div class="proj-presets-lbl">✦ 빠른 시작 프리셋 (선택 시 기본 브랜치·머지 전략·설명 자동 입력)</div>
            <div class="proj-presets-row" role="group" aria-label="프로젝트 스타터 프리셋">
              ${Object.entries(PROJ_PRESETS).map(([k, p]) => `
                <button type="button" class="proj-preset-btn" data-proj-preset="${k}" aria-pressed="false">
                  <span>${esc(p.label)}</span>
                  <small>${esc(p.sub)}</small>
                </button>
              `).join('')}
            </div>
            <span class="sr-only" id="projPresetLive" aria-live="polite"></span>
          </div>
        ` : ''}
        <div class="field-grid" style="margin-top:8px">
          <div class="f-group"><label for="mpId">Project ID</label><input id="mpId" ${isEdit ? 'disabled' : ''} value="${esc(proj?.project_id || '')}" placeholder="자동 생성 가능"></div>
          <div class="f-group"><label for="mpBranch">기본 브랜치</label><input id="mpBranch" value="${esc(proj?.default_branch || 'main')}"></div>
          <div class="f-group"><label for="mpStatus">상태</label>
            <select id="mpStatus">${['active', 'paused', 'archived'].map(s => `<option value="${s}" ${proj?.status === s ? 'selected' : ''}>${s}</option>`).join('')}</select>
          </div>
          <div class="f-group"><label for="mpEnv">배포 환경</label><input id="mpEnv" value="${esc(proj?.deploy_env || '')}" placeholder="production"></div>
          <div class="f-group"><label for="mpUrl">배포 URL</label><input id="mpUrl" value="${esc(proj?.deploy_url || '')}" placeholder="https://team.example.com"></div>
          <div class="f-group full"><label for="mpLocalPath">로컬 저장소 경로 (TODO·.sdd·.todo-flow 자동 스캔, 선택)</label><input id="mpLocalPath" value="${esc(proj?.local_path || '')}" placeholder="/path/to/local/repo"></div>
          <div class="f-group"><label for="mpDrift">커밋 늦음 경고 임계(N)</label><input id="mpDrift" type="number" value="${proj?.drift_warn_n ?? 20}"></div>
          <div class="f-group"><label for="mpMerge">머지 전략</label>
            <select id="mpMerge">${['squash', 'merge', 'rebase'].map(s => `<option value="${s}" ${proj?.merge_strategy === s ? 'selected' : ''}>${s}</option>`).join('')}</select>
          </div>
          <div class="f-group full"><label for="mpDesc">설명</label><textarea id="mpDesc" rows="2">${esc(proj?.description || '')}</textarea></div>
          <div class="f-group"><label for="mpCi"><input type="checkbox" id="mpCi" ${proj?.ci_ready ? 'checked' : ''}> CI 준비 완료</label></div>
          <div class="f-group"><label for="mpRule"><input type="checkbox" id="mpRule" ${proj?.ruleset_ready ? 'checked' : ''}> Ruleset 준비 완료</label></div>
        </div>
      </details>
    `, async () => {
      const nameVal = document.getElementById('mpName').value.trim();
      const rawRepo = document.getElementById('mpRepo').value.trim();
      const pidVal = document.getElementById('mpId').value.trim();
      const repoVal = (!isEdit && !rawRepo) ? deriveLocalRepoSlug(nameVal, pidVal) : rawRepo;
      const payload = {
        name: nameVal,
        repo: repoVal,
        default_branch: document.getElementById('mpBranch').value.trim() || 'main',
        status: document.getElementById('mpStatus').value,
        deploy_env: document.getElementById('mpEnv').value.trim(),
        deploy_url: document.getElementById('mpUrl').value.trim(),
        local_path: document.getElementById('mpLocalPath').value.trim(),
        drift_warn_n: Number(document.getElementById('mpDrift').value || 20),
        merge_strategy: document.getElementById('mpMerge').value,
        description: document.getElementById('mpDesc').value.trim(),
        ci_ready: document.getElementById('mpCi').checked ? 1 : 0,
        ruleset_ready: document.getElementById('mpRule').checked ? 1 : 0
      };
      const idemHeaders = idempotencyHeaders(currentModalIdempotencyKey());
      if (!isEdit) {
        if (pidVal) payload.project_id = pidVal;
        await api('/api/projects', { method: 'POST', headers: idemHeaders, body: JSON.stringify(payload) });
        toast('프로젝트가 등록되었습니다.', 'ok');
      } else {
        await api(`/api/projects/${encodeURIComponent(proj.project_id)}`, { method: 'PATCH', headers: idemHeaders, body: JSON.stringify(payload) });
        toast('프로젝트 정보가 수정되었습니다.', 'ok');
      }
      closeModal(true);
      await refreshAll();
    }, isEdit, async () => {
      if (!confirm(`${proj.project_id} 프로젝트를 보관하시겠습니까?`)) return;
      await api(`/api/projects/${encodeURIComponent(proj.project_id)}`, {
        method: 'DELETE',
        headers: idempotencyHeaders(`${currentModalIdempotencyKey()}-archive`),
      });
      toast('프로젝트가 보관되었습니다.', 'ok');
      if (state.projectId === proj.project_id) state.projectId = '';
      closeModal(true);
      await refreshAll();
    });

    if (!isEdit) {
      document.querySelectorAll('[data-proj-preset]').forEach(btn => {
        btn.addEventListener('click', () => {
          const p = PROJ_PRESETS[btn.dataset.projPreset];
          if (!p) return;
          document.querySelectorAll('[data-proj-preset]').forEach(b => b.setAttribute('aria-pressed', b === btn ? 'true' : 'false'));
          const brEl = document.getElementById('mpBranch');
          const envEl = document.getElementById('mpEnv');
          const mgEl = document.getElementById('mpMerge');
          const drEl = document.getElementById('mpDrift');
          const descEl = document.getElementById('mpDesc');
          if (brEl) brEl.value = p.branch;
          if (envEl) envEl.value = p.env;
          if (mgEl) mgEl.value = p.merge;
          if (drEl) drEl.value = String(p.drift);
          if (descEl) descEl.value = p.desc;
          const live = document.getElementById('projPresetLive');
          if (live) live.textContent = `${p.label} 프리셋이 적용되었습니다.`;
        });
      });
    }
  }

  function openAddMilestoneModal() {
    const pid = activeProjectIdFallback();
    openModal('새 목표 추가', `
      <div class="field-grid">
        <div class="f-group"><label>목표 번호 (선택)</label><input id="mmId" placeholder="비워 두면 자동 생성"></div>
        <div class="f-group"><label>제목</label><input id="mmTitle" required></div>
        <div class="f-group"><label>시작일</label><input id="mmStart" type="date"></div>
        <div class="f-group"><label>마감일</label><input id="mmDue" type="date"></div>
        <div class="f-group full"><label>완료 기준</label><textarea id="mmCrit" rows="2"></textarea></div>
      </div>
    `, async () => {
      await api('/api/milestones', {
        method: 'POST',
        headers: idempotencyHeaders(currentModalIdempotencyKey()),
        body: JSON.stringify({
          project_id: pid,
          milestone_id: document.getElementById('mmId').value.trim() || undefined,
          title: document.getElementById('mmTitle').value.trim(),
          start_at: parseIsoDateMs(document.getElementById('mmStart').value, false),
          due_at: parseIsoDateMs(document.getElementById('mmDue').value, true),
          goal_criteria: document.getElementById('mmCrit').value.trim()
        })
      });
      toast('목표가 추가됐어요.', 'ok');
      closeModal();
      await refreshAll();
    });
  }

  function iGaKo(word) {
    const s = String(word || '').trim();
    if (!s) return '이';
    const last = s.charCodeAt(s.length - 1);
    if (last >= 0xAC00 && last <= 0xD7A3) {
      return ((last - 0xAC00) % 28 === 0) ? '가' : '이';
    }
    return '이';
  }

  function computeThreeStepSetupModel() {
    const projs = (state.projects || []).filter(p => p && p.status !== 'archived');
    const devs = (state.devices || []).filter(d => d && !isDeviceRevoked(d));
    const devCounts = summarizeDevicePresence(state.devices || []);
    const totalTasks = projs.reduce((acc, p) => acc + Number((p.summary && p.summary.task_total) || 0), 0)
      || (state.tasks || []).filter(t => t && t.status !== 'cancelled').length;

    const steps = [
      {
        id: 'project',
        title: '프로젝트 만들기',
        done: projs.length > 0,
        subDone: `프로젝트 ${projs.length}개가 준비됐어요`,
        subTodo: '함께 진행할 프로젝트 이름을 먼저 적어요',
        cta: '프로젝트 만들기'
      },
      {
        id: 'computer',
        title: '컴퓨터 연결하기',
        done: devs.length > 0,
        subDone: `컴퓨터 ${devCounts.online}/${devCounts.total}대 연결됨`,
        subTodo: '도구 하나를 고르고 한 줄을 붙여넣어 연결해요',
        cta: '컴퓨터 연결하기'
      },
      {
        id: 'task',
        title: '첫 할일 맡기기',
        done: totalTasks > 0,
        subDone: `할일 ${totalTasks}건이 올라와 있어요`,
        subTodo: '한 문장으로 첫 할일을 적어 바로 맡겨 보세요',
        cta: '첫 할일 맡기기'
      }
    ];
    const doneCount = steps.filter(s => s.done).length;
    const firstTodoIdx = steps.findIndex(s => !s.done);
    return {
      steps,
      doneCount,
      total: steps.length,
      pct: Math.round((doneCount / steps.length) * 100),
      firstTodoIdx
    };
  }

  function renderThreeStepSetupHtml(activeStepId = '') {
    const model = computeThreeStepSetupModel();
    const expandedId = activeStepId && model.steps.some(s => s.id === activeStepId)
      ? activeStepId
      : (model.firstTodoIdx >= 0 ? model.steps[model.firstTodoIdx].id : model.steps[0].id);
    const checkSvg = '<svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="3" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><polyline points="20 6 9 17 4 12"/></svg>';
    return `
      <div class="ob-card" data-three-step-card role="region" aria-label="세 걸음 시작하기">
        <div class="ob-card-head">
          <div class="ob-card-head-row">
            <span class="ob-card-title" style="text-wrap:balance">세 걸음으로 시작하기</span>
            <span class="ob-card-count tabular-nums">${model.doneCount}/${model.total}</span>
          </div>
          <div class="ob-progress-track" role="progressbar" aria-valuemin="0" aria-valuemax="${model.total}" aria-valuenow="${model.doneCount}">
            <div class="ob-progress-fill" style="width:${model.pct}%"></div>
          </div>
        </div>
        <div class="ob-step-list">
          ${model.steps.map((s, idx) => {
            const isOpen = s.id === expandedId;
            const panelId = `tsStepPanel_${s.id}`;
            return `
              <div class="ob-step-wrap${s.done ? ' is-done' : ''}${isOpen ? ' is-active' : ''}">
                <button type="button" class="ob-step${s.done ? ' is-done' : ''}${isOpen ? ' is-active' : ''}" data-ts-toggle="${esc(s.id)}" aria-expanded="${isOpen ? 'true' : 'false'}" aria-controls="${panelId}">
                  <span class="ob-step-ico" aria-hidden="true">${s.done ? checkSvg : idx + 1}</span>
                  <span class="ob-step-body">
                    <span class="ob-step-title">${idx + 1}. ${esc(s.title)}</span>
                    <span class="ob-step-sub">${esc(s.done ? s.subDone : s.subTodo)}</span>
                  </span>
                </button>
                <div id="${panelId}"${isOpen ? '' : ' hidden'} style="padding:0 16px 12px 49px;display:${isOpen ? 'flex' : 'none'};align-items:center;gap:8px;flex-wrap:wrap">
                  <button type="button" class="btn sm primary" data-ts-act="${esc(s.id)}">${esc(s.cta)}</button>
                </div>
              </div>`;
          }).join('')}
        </div>
      </div>`;
  }

  function bindThreeStepSetup(rootEl, opts = {}) {
    if (!rootEl) return;
    const onAction = opts && typeof opts.onAction === 'function' ? opts.onAction : null;
    rootEl.querySelectorAll('[data-ts-toggle]').forEach(btn => {
      btn.addEventListener('click', () => {
        const targetId = btn.dataset.tsToggle;
        rootEl.querySelectorAll('[data-ts-toggle]').forEach(other => {
          const isOpen = other.dataset.tsToggle === targetId;
          other.setAttribute('aria-expanded', isOpen ? 'true' : 'false');
          other.classList.toggle('is-active', isOpen);
          const panel = rootEl.querySelector(`#tsStepPanel_${other.dataset.tsToggle}`);
          if (panel) {
            panel.hidden = !isOpen;
            panel.style.display = isOpen ? 'flex' : 'none';
          }
        });
      });
    });
    rootEl.querySelectorAll('[data-ts-act]').forEach(btn => {
      btn.addEventListener('click', () => {
        const act = btn.dataset.tsAct;
        if (onAction) onAction(act);
        if (act === 'project') openProjectModal(null);
        else if (act === 'computer') openAddDeviceModal();
        else if (act === 'task') openAddTaskModal(null);
      });
    });
  }

  if (typeof window !== 'undefined') {
    window.computeThreeStepSetupModel = computeThreeStepSetupModel;
    window.renderThreeStepSetupHtml = renderThreeStepSetupHtml;
    window.bindThreeStepSetup = bindThreeStepSetup;
  }

  function openAddTaskModal(parentTaskId) {
    const pid = activeProjectIdFallback();
    const arList = state.areas || [];
    const approvedAreas = arList.filter(a => a && (a.status === 'approved' || a.approved_by));
    const areaPool = approvedAreas.length ? approvedAreas : arList;
    const singleApprovedArea = areaPool.length === 1
      ? areaPool[0]
      : (approvedAreas.length === 1 ? approvedAreas[0] : null);
    const defaultAreaId = singleApprovedArea
      ? singleApprovedArea.area_id
      : (areaPool[0]?.area_id || arList[0]?.area_id || '');
    const showAreaSelect = arList.length > 1;
    const msList = (state.overview && Array.isArray(state.overview.milestones) && state.overview.milestones.length)
      ? state.overview.milestones
      : (state.milestones || []);
    const prefillMsId = state.milestoneId || '';
    const TASK_PRESETS = [
      { label: '기능 만들기', title: '핵심 기능 구현 및 테스트 작성' },
      { label: '오류 고치기', title: '재현 확인 후 원인 수정' },
      { label: '점검하기', title: '보안·권한 경계 점검' },
      { label: '문서 정리', title: '안내 문서 최신화' }
    ];
    openModal(parentTaskId ? '하위 할일 맡기기' : '새 할일 맡기기', `
      <div class="f-group">
        <label for="mtTitle" class="sr-only">무엇을 할까요?</label>
        <input id="mtTitle" type="text" required aria-required="true" placeholder="무엇을 할까요?" autocomplete="off" style="font-size:15px;padding:10px 12px">
      </div>
      <div style="display:flex;flex-wrap:wrap;gap:6px;align-items:center" role="group" aria-label="빠른 설정">
        <div class="pill-select" style="height:30px">
          <label for="mtAssignee">담당</label>
          <select id="mtAssignee" aria-label="담당 선택">${buildAssigneeSelectOptionsHtml(pid, '', { unassignedLabel: '나중에 정하기' })}</select>
        </div>
        <div class="pill-select" style="height:30px">
          <label for="mtMs">목표</label>
          <select id="mtMs" aria-label="목표 선택">
            <option value=""${!prefillMsId ? ' selected' : ''}>없음</option>
            ${msList.map(m => `<option value="${esc(m.milestone_id)}"${m.milestone_id === prefillMsId ? ' selected' : ''}>${esc(m.title || '목표')}</option>`).join('')}
          </select>
        </div>
        <div class="pill-select" style="height:30px">
          <label for="mtDue">마감</label>
          <input id="mtDue" type="date" aria-label="마감일" style="border:0;background:transparent;font-weight:700;font-size:11.5px;color:var(--text);outline:none">
        </div>
      </div>
      ${!showAreaSelect ? `<input type="hidden" id="mtArea" value="${esc(defaultAreaId)}">` : ''}
      <p class="onb-status err" id="mtInlineErr" role="alert" hidden></p>
      <details class="onb-adv">
        <summary>더 적기</summary>
        <div style="display:flex;flex-direction:column;gap:10px;margin-top:10px">
          <div class="mob-starter-presets" role="group" aria-label="빠른 할일 예시" style="margin:0">
            <span class="mob-starter-presets-lbl">빠른 예시</span>
            ${TASK_PRESETS.map((p, i) => `<button type="button" class="mob-starter-chip" data-task-preset="${i}">${esc(p.label)}</button>`).join('')}
          </div>
          <div class="field-grid">
            ${showAreaSelect ? `
              <div class="f-group"><label for="mtArea">영역</label>
                <select id="mtArea">${arList.map(a => `<option value="${esc(a.area_id)}"${a.area_id === defaultAreaId ? ' selected' : ''}>${esc(a.name)}</option>`).join('')}</select>
              </div>
            ` : ''}
            <div class="f-group"><label for="mtPrio">중요도</label>
              <select id="mtPrio"><option value="P0">P0 · 가장 급함</option><option value="P1" selected>P1 · 보통</option><option value="P2">P2 · 천천히</option></select>
            </div>
            <div class="f-group"><label for="mtStart">시작일</label><input id="mtStart" type="date"></div>
            <div class="f-group"><label for="mtParent">상위 할일</label><input id="mtParent" value="${esc(parentTaskId || '')}" placeholder="선택"></div>
            <div class="f-group full"><label for="mtDesc">상세 설명</label><textarea id="mtDesc" rows="3" placeholder="무엇을·왜·어떻게 할지 적어 주세요"></textarea></div>
            <div class="f-group"><label for="mtSpec">관련 문서·링크</label><input id="mtSpec" placeholder="docs/... 또는 https://..." autocapitalize="off" spellcheck="false"></div>
            <div class="f-group"><label for="mtIssue">GitHub 이슈 번호</label><input id="mtIssue" type="number" inputmode="numeric" placeholder="예: 101"></div>
            <div class="f-group full"><label for="mtCriteria">완료 기준 (한 줄씩)</label><textarea id="mtCriteria" rows="2" placeholder="한 줄에 하나씩 적어 주세요"></textarea></div>
          </div>
        </div>
      </details>
    `, async () => {
      const titleInp = document.getElementById('mtTitle');
      const errEl = document.getElementById('mtInlineErr');
      const titleVal = (titleInp?.value || '').trim();
      if (!titleVal) {
        if (titleInp) {
          titleInp.setAttribute('aria-invalid', 'true');
          titleInp.setAttribute('aria-describedby', 'mtInlineErr');
          titleInp.focus();
        }
        if (errEl) {
          errEl.textContent = '할일을 한 문장으로 적어 주세요.';
          errEl.hidden = false;
        }
        return;
      }
      if (titleInp) {
        titleInp.removeAttribute('aria-invalid');
        titleInp.removeAttribute('aria-describedby');
      }
      if (errEl) { errEl.textContent = ''; errEl.hidden = true; }
      const uxiSpecVal = (document.getElementById('mtSpec')?.value || '').trim();
      const uxiSpecIsUrl = /^https?:\/\//i.test(uxiSpecVal);
      const uxiCriteriaLines = (document.getElementById('mtCriteria')?.value || '').split('\n').map(s => s.trim()).filter(Boolean);
      const assigneeRaw = (document.getElementById('mtAssignee')?.value || '').trim();
      const assignPayload = assigneeRaw ? buildAssigneePatchPayload(assigneeRaw) : {};
      const areaVal = (document.getElementById('mtArea')?.value || defaultAreaId || '').trim();
      const taskBody = {
        project_id: pid,
        area_id: areaVal,
        milestone_id: document.getElementById('mtMs')?.value || null,
        parent_task_id: (document.getElementById('mtParent')?.value || '').trim() || null,
        title: titleVal,
        priority: document.getElementById('mtPrio')?.value || 'P1',
        start_at: parseIsoDateMs(document.getElementById('mtStart')?.value || '', false),
        due_at: parseIsoDateMs(document.getElementById('mtDue')?.value || '', true),
        description: (document.getElementById('mtDesc')?.value || '').trim(),
        spec_path: uxiSpecVal && !uxiSpecIsUrl ? uxiSpecVal : null,
        spec_url: uxiSpecVal && uxiSpecIsUrl ? uxiSpecVal : null,
        issue_number: document.getElementById('mtIssue')?.value ? Number(document.getElementById('mtIssue').value) : null,
        acceptance_criteria: uxiCriteriaLines.map((text, i) => ({ id: `ac-${i + 1}`, text, done: false }))
      };
      if (assignPayload.assignee_kind === 'human') {
        taskBody.assignee_kind = 'human';
        taskBody.assignee_person_id = assignPayload.assignee_person_id;
      } else if (assignPayload.assignee_kind === 'agent') {
        taskBody.assignee_kind = 'agent';
        taskBody.assignee_id = assignPayload.assignee_id;
      }
      try {
        await api('/api/tasks', {
          method: 'POST',
          headers: idempotencyHeaders(currentModalIdempotencyKey()),
          body: JSON.stringify(taskBody)
        });
        toast('할일을 맡겼어요.', 'ok');
        closeModal(true);
        await refreshAll();
      } catch (err) {
        if (errEl) {
          errEl.textContent = (err && err.message) ? err.message : '할일을 추가하지 못했어요.';
          errEl.hidden = false;
        } else {
          toast(err.message, 'err');
        }
      }
    }, false, null, { submitBusyLabel: '맡기는 중…' });
    const submitBtn = document.getElementById('btnSubmitModal');
    if (submitBtn) submitBtn.textContent = '맡기기';
    document.getElementById('mtTitle')?.addEventListener('input', e => {
      if (e.currentTarget.value.trim()) {
        e.currentTarget.removeAttribute('aria-invalid');
        e.currentTarget.removeAttribute('aria-describedby');
        const errEl = document.getElementById('mtInlineErr');
        if (errEl) { errEl.textContent = ''; errEl.hidden = true; }
      }
    });
    document.querySelectorAll('[data-task-preset]').forEach(btn => btn.addEventListener('click', () => {
      const p = TASK_PRESETS[Number(btn.dataset.taskPreset)];
      if (!p) return;
      const tEl = document.getElementById('mtTitle');
      if (tEl) { tEl.value = p.title; tEl.focus(); }
      triggerMobHaptic();
    }));
  }

  function openAddAreaModal() {
    const pid = activeProjectIdFallback();
    openModal('새 영역 경계 추가', `
      <div class="field-grid">
        <div class="f-group"><label for="maName">영역명</label><input id="maName" required aria-required="true" placeholder="예: billing"></div>
        <div class="f-group"><label for="maHost">담당 컴퓨터</label><input id="maHost" placeholder="예: mac"></div>
        <div class="f-group full"><label for="maGlobs">경계 Glob (쉼표 구분)</label><input id="maGlobs" required aria-required="true" placeholder="src/billing/**"></div>
      </div>
    `, async () => {
      const globs = document.getElementById('maGlobs').value.split(',').map(s => s.trim()).filter(Boolean);
      const idemKey = currentModalIdempotencyKey();
      const created = await api('/api/areas', {
        method: 'POST',
        headers: idempotencyHeaders(idemKey),
        body: JSON.stringify({
          project_id: pid,
          name: document.getElementById('maName').value.trim(),
          owner_host: document.getElementById('maHost').value.trim() || undefined,
          scope_globs: globs
        })
      });
      const createdId = created?.area_id || created?.area?.area_id || '';
      let approvedNow = Boolean(created?.approved_by || created?.area?.approved_by || created?.status === 'approved');
      if (!approvedNow && createdId) {
        try {
          await api(`/api/areas/${encodeURIComponent(createdId)}/approve`, {
            method: 'POST',
            headers: idempotencyHeaders(`${idemKey}-approve`),
            body: JSON.stringify({ approved_by: 'human' })
          });
          approvedNow = true;
        } catch (err) {
          const status = Number(err?.status || 0);
          const msg = String(err?.message || '');
          if (status === 409 || /already approved|이미 승인/i.test(msg)) {
            approvedNow = true;
          } else if (status !== 403 && !/\b403\b|forbidden|권한/i.test(msg)) {
            console.warn('area auto-approve skipped:', err);
          }
        }
      }
      toast(approvedNow ? '영역을 만들고 승인했어요' : '영역이 제안되었습니다 (승인 대기)', 'ok');
      closeModal();
      await refreshAll();
    });
  }

  function openAddThreadModal() {
    const pid = activeProjectIdFallback();
    const arList = state.areas || [];
    const THR_PRESETS = [
      { label: '확인 요청', title: 'DB·보안 변경 확인 요청', kind: 'decision', sev: 'critical' },
      { label: '막힘 이슈', title: '의존성·테스트 막힘 원인 해결', kind: 'blocker', sev: 'critical' },
      { label: '영역 합의', title: '교차 영역 API 계약 변경 합의', kind: 'agreement', sev: 'warn' }
    ];
    openModal('새 결정 열기', `
      <div class="mob-starter-presets" role="group" aria-label="빠른 결정 예시">
        <span class="mob-starter-presets-lbl">빠른 예시</span>
        ${THR_PRESETS.map((p, i) => `<button type="button" class="mob-starter-chip" data-thr-preset="${i}">${esc(p.label)}</button>`).join('')}
      </div>
      <div class="field-grid">
        <div class="f-group full"><label for="mthTitle">제목</label><input id="mthTitle" required placeholder="예: API 스키마 변경 결정"></div>
        <div class="f-group"><label for="mthKind">종류</label><select id="mthKind"><option value="decision">확정</option><option value="risk">늦어질 수 있음</option><option value="agreement">협의</option><option value="blocker">막힘</option></select></div>
        <div class="f-group"><label for="mthSev">심각도</label><select id="mthSev"><option value="info">info</option><option value="warn" selected>warn</option><option value="critical">critical</option></select></div>
        <div class="f-group full"><label for="mthArea">영역</label><select id="mthArea"><option value="">없음</option>${arList.map(a => `<option value="${esc(a.area_id)}">${esc(a.name)}</option>`).join('')}</select></div>
        <div class="f-group full"><label for="mthQuestion">핵심 결정 질문 <span class="muted">(선택)</span></label><input id="mthQuestion" placeholder="예: 외부 API 계약을 v2로 올릴까요?"></div>
        <div class="f-group full"><label for="mthSummary">현재 상황 요약 <span class="muted">(선택)</span></label><textarea id="mthSummary" rows="2" placeholder="10초 안에 이해할 수 있게 배경과 막힌 지점을 적어주세요"></textarea></div>
        <div class="f-group full"><label for="mthWaitingOn">대기 대상 <span class="muted">(선택)</span></label><select id="mthWaitingOn"><option value="">자동 판단</option><option value="human">대표(PM)</option><option value="agent">에이전트</option><option value="external">외부 응답자</option></select></div>
      </div>
    `, async () => {
      await api('/api/threads', {
        method: 'POST',
        headers: idempotencyHeaders(currentModalIdempotencyKey()),
        body: JSON.stringify({
          project_id: pid,
          title: document.getElementById('mthTitle').value.trim(),
          kind: document.getElementById('mthKind').value,
          severity: document.getElementById('mthSev').value,
          area_id: document.getElementById('mthArea').value || undefined,
          decision_question: document.getElementById('mthQuestion')?.value.trim() || undefined,
          context_summary: document.getElementById('mthSummary')?.value.trim() || undefined,
          waiting_on: document.getElementById('mthWaitingOn')?.value || undefined,
          created_by: 'human'
        })
      });
      toast('결정이 등록됐어요.', 'ok');
      closeModal();
      await refreshAll();
    });
    document.querySelectorAll('[data-thr-preset]').forEach(btn => btn.addEventListener('click', () => {
      const p = THR_PRESETS[Number(btn.dataset.thrPreset)];
      if (!p) return;
      const tEl = document.getElementById('mthTitle');
      const kEl = document.getElementById('mthKind');
      const sEl = document.getElementById('mthSev');
      if (tEl) tEl.value = p.title;
      if (kEl) kEl.value = p.kind;
      if (sEl) sEl.value = p.sev;
      triggerMobHaptic();
    }));
  }

  function detectUserOsKey() {
    const plat = String((navigator.userAgentData && navigator.userAgentData.platform) || navigator.platform || navigator.userAgent || '').toLowerCase();
    if (plat.includes('win')) return 'windows';
    if (plat.includes('linux') && !plat.includes('mac')) return 'linux';
    return 'macos';
  }

  function openAddDeviceModal() {
    let selectedOs = detectUserOsKey();
    let selectedClient = 'claude';
    let mcpIssued = null;
    let tokenIssuedUncopied = false;
    let stepState = { named: false, issued: false, copied: false, connected: false };
    let watchPollTimer = null;
    let watchWaitHintTimer = null;
    let watchBaseline = new Map();
    let watchedHostId = '';
    function isLoopbackUrl(raw) {
      const s = String(raw || '').trim();
      if (!s) return false;
      try {
        const u = new URL(s);
        const h = String(u.hostname || '').toLowerCase();
        return h === 'localhost' || h === '127.0.0.1' || h === '::1' || h === '[::1]' || h === '0.0.0.0' || /^127\./.test(h);
      } catch {
        return /^https?:\/\/(localhost|127\.\d+\.\d+\.\d+|\[::1\]|::1|0\.0\.0\.0)(:|\/|$)/i.test(s);
      }
    }
    const configuredPublicUrl = String(state.peoplePublicUrl || '').trim();
    const defaultTeamdUrl = (configuredPublicUrl && !isLoopbackUrl(configuredPublicUrl))
      ? configuredPublicUrl.replace(/\/+$/, '')
      : (API_BASE || location.origin);
    const initialLoopback = isLoopbackUrl(defaultTeamdUrl);
    const DEFAULT_MCP_TOOLS = [
      'team_overview', 'list_tasks', 'next_task', 'claim_task',
      'create_task', 'update_task', 'log_task_entry', 'get_task_timeline',
      'list_area_commits', 'list_project_members', 'assign_project_member',
      'heartbeat', 'submit_evidence', 'open_decision', 'check_decisions',
      'update_area', 'update_project', 'update_decision', 'ask_user_question', 'gateway_list_connections', 'gateway_call_tool'
    ];
    const MCP_CLIENTS = {
      claude: {
        label: 'Claude Code',
        configPath: '~/.claude.json (또는 claude mcp add CLI)',
        snippetKey: 'claude_code'
      },
      codex: {
        label: 'Codex',
        configPath: '~/.codex/config.toml',
        snippetKey: 'codex_toml'
      },
      cursor: {
        label: 'Cursor',
        configPath: '.cursor/mcp.json',
        snippetKey: 'cursor_json'
      },
      generic: {
        label: '기타',
        configPath: 'mcp_config.json (Streamable HTTP)',
        snippetKey: 'generic_json'
      }
    };
    const FIRST_AGENT_PROMPT = 'peers-team MCP 도구 team_overview, next_task, list_project_members를 호출해 현재 프로젝트·할당 가능한 과제·참여자 로스터를 확인해줘. 프로젝트에 투입되면 assign_project_member로 역할과 담당 영역을 등록하고, 새 과제는 create_task로, 기존 과제는 update_task로 설명·설계 경로/링크·이슈·완료 기준 체크리스트를 채워줘. 작업 시작과 상태 변화는 claim_task와 heartbeat로 보고하고, 진척·차단·결정은 log_task_entry에 worklog/blocker/decision으로 남겨줘. 작업이 끝나면 확인할 내용과 네 모델을 log_task_entry에 남기고 claim_task로 verifying으로 옮겨줘. 완료는 다른 에이전트의 검증과 PR 병합, 또는 내가 콘솔에서 확인해야 돼.';

    function buildClientSnippet(clientKey, issued) {
      if (!issued) return '';
      const sn = issued.snippets || {};
      const ep = issued.mcp_url || `${(document.getElementById('onbMcpTeamdUrl')?.value || defaultTeamdUrl).replace(/\/$/, '')}/mcp`;
      const tok = issued.token || '<TOKEN>';
      if (clientKey === 'claude') {
        return sn.claude_code || `claude mcp add --transport http peers-team "${ep}" --header "Authorization: Bearer ${tok}"`;
      }
      if (clientKey === 'codex') {
        return sn.codex_toml || `[mcp_servers.peers-team]\nurl = "${ep}"\nhttp_headers = { Authorization = "Bearer ${tok}" }`;
      }
      if (clientKey === 'cursor') {
        return JSON.stringify({
          mcpServers: {
            'peers-team': {
              url: ep,
              headers: { Authorization: `Bearer ${tok}` }
            }
          }
        }, null, 2);
      }
      if (clientKey === 'windsurf') {
        return JSON.stringify({
          mcpServers: {
            'peers-team': {
              serverUrl: ep,
              headers: { Authorization: `Bearer ${tok}` }
            }
          }
        }, null, 2);
      }
      return sn.generic_json || JSON.stringify({
        mcpServers: {
          'peers-team': {
            type: 'http',
            url: ep,
            headers: { Authorization: `Bearer ${tok}` }
          }
        }
      }, null, 2);
    }

    function buildRelayFlagsText() {
      const rel = state.healthSnap && state.healthSnap.relay ? state.healthSnap.relay : null;
      const rUrl = (rel && rel.relay_url) || 'wss://relay.example.com';
      const rHost = (rel && rel.host_id) || '<TEAM_HOST_ID>';
      const rPub = (rel && rel.sign_pub) || '<HOST_ED25519_SIGN_PUB_B64>';
      if (selectedOs === 'windows') {
        return `$env:PEERS_RELAY_URL="${rUrl}"\n$env:PEERS_RELAY_HOST_ID="${rHost}"\n$env:PEERS_RELAY_HOST_PUB="${rPub}"`;
      }
      return `export PEERS_RELAY_URL="${rUrl}"\nexport PEERS_RELAY_HOST_ID="${rHost}"\nexport PEERS_RELAY_HOST_PUB="${rPub}"`;
    }

    openModal('컴퓨터 연결하기', `
      <div class="onb-guard-bar" id="onbUncopiedGuard" role="alert" hidden>
        <div><b>${f4Icon('warn', 13)} 잠깐만요:</b> 아직 위 명령을 복사하지 않았어요. 창을 닫으면 다시 보기 어려워요.</div>
        <div style="display:flex;gap:6px;flex-wrap:wrap">
          <button type="button" class="btn xs primary" id="btnOnbGuardStay">돌아가서 복사</button>
          <button type="button" class="btn xs danger-outline" id="btnOnbGuardClose">그냥 닫기</button>
        </div>
      </div>

      <div class="mob-enroll-banner" id="mobEnrollBanner" role="status" aria-live="polite" hidden>
        <b>✓ 연결 링크를 불러왔어요</b>
        <span id="mobEnrollBannerSub">주소에서 코드를 안전하게 지웠어요. 아래 명령을 실행하세요.</span>
      </div>

      <div class="onb-tablist" role="tablist" aria-label="연결 방법">
        <button type="button" class="onb-tab" id="tabOnbMcp" role="tab" aria-selected="true" aria-controls="panelOnbMcp" tabindex="0"><span aria-hidden="true">${f4Icon('bolt', 14)}</span> 바로 연결 (권장)</button>
        <button type="button" class="onb-tab" id="tabOnbInstaller" role="tab" aria-selected="false" aria-controls="panelOnbInstaller" tabindex="-1"><span aria-hidden="true">${f4Icon('box', 14)}</span> 상시 프로그램 설치</button>
      </div>

      <section class="onb-panel" id="panelOnbMcp" role="tabpanel" aria-labelledby="tabOnbMcp">
        <div class="f-group">
          <span class="f-label" id="onbMcpPresetLabel">1. 어떤 도구를 쓰나요?</span>
          <div class="onb-mcp-presets" id="onbMcpPresetSeg" role="group" aria-labelledby="onbMcpPresetLabel" style="grid-template-columns:repeat(4,minmax(0,1fr))">
            <button type="button" class="os-seg-btn active" data-mcp-client="claude" data-preset="claude_code" aria-pressed="true">Claude Code</button>
            <button type="button" class="os-seg-btn" data-mcp-client="codex" data-preset="codex_toml" aria-pressed="false">Codex</button>
            <button type="button" class="os-seg-btn" data-mcp-client="cursor" data-preset="cursor_json" aria-pressed="false">Cursor</button>
            <button type="button" class="os-seg-btn" data-mcp-client="generic" data-preset="generic_json" aria-pressed="false">기타</button>
          </div>
        </div>

        <div class="onb-result" id="onbMcpResultBox" aria-live="polite">
          <div style="display:flex;align-items:center;justify-content:space-between;gap:6px;flex-wrap:wrap">
            <span class="f-label" id="onbMcpSnippetHeading" style="margin:0">2. 한 줄을 복사해 실행하세요 (Claude Code)</span>
            <span class="badge ok" id="onbMcpIssuedBadge" hidden>준비됨</span>
          </div>
          <div class="onb-snippet-box">
            <pre><code id="onbMcpSnippet">명령을 준비하는 중…</code></pre>
            <button type="button" class="btn sm primary" id="btnCopyMcpSnippet" aria-label="연결 명령 복사" disabled>복사</button>
          </div>
          <div id="onbMcpStatusWrap" style="display:flex;align-items:center;justify-content:space-between;gap:8px;flex-wrap:wrap" hidden>
            <p class="onb-status err" id="onbMcpStatus" role="alert" style="margin:0;flex:1" hidden></p>
            <button type="button" class="btn xs" id="btnIssueMcpToken">다시 시도</button>
          </div>
        </div>

        <div class="onb-hb-banner" id="onbHbBanner" role="status" aria-live="polite">
          <span id="onbHbBannerTxt">기다리는 중… 위 한 줄을 실행하면 여기에 바로 떠요.</span>
          <span id="onbHbBannerAct" style="display:flex;align-items:center;gap:6px">
            <span class="badge cyan" id="onbHbBannerState">기다리는 중…</span>
            <button type="button" class="btn sm primary" id="btnOnbFirstTask" hidden>첫 할일 맡기기</button>
          </span>
        </div>

        <details class="onb-adv" id="onbMcpTroubleDetails">
          <summary>잘 안 되나요?</summary>
          <div style="display:flex;flex-direction:column;gap:10px;margin-top:10px">
            <div class="field-grid">
              <div class="f-group">
                <label for="onbMcpDisplayName">컴퓨터 이름 (선택)</label>
                <input id="onbMcpDisplayName" type="text" placeholder="예: 내 맥북" autocomplete="off">
              </div>
              <div class="f-group">
                <label for="onbMcpTeamdUrl">연결 주소</label>
                <input id="onbMcpTeamdUrl" type="url" value="${esc(defaultTeamdUrl)}" placeholder="https://team.example.com" autocomplete="off" aria-describedby="onbMcpUrlHint${initialLoopback ? ' onbMcpLoopbackWarn' : ''}">
                <span id="onbMcpUrlHint" class="muted" style="font-size:10px">http:// 또는 https:// 로 시작하는 주소를 입력하세요.</span>
              </div>
            </div>

            <div class="onb-guard-bar" id="onbMcpLoopbackWarn" role="alert"${initialLoopback ? '' : ' hidden'}>
              <div><b>${f4Icon('warn', 13)} 다른 컴퓨터에서는 이 주소로 연결할 수 없어요:</b> 지금 주소는 내 컴퓨터 전용(<code>127.0.0.1</code> / <code>localhost</code>)입니다. 외부 주소(Tailscale IP·HTTPS 도메인)를 입력하거나 <button type="button" class="ob-link-btn" data-onb-go-public-url>팀 화면에서 외부 주소를 먼저 설정</button>해 주세요.</div>
            </div>

            <div class="onb-live-bar" role="region" aria-label="연결 상태 점검">
              <div class="onb-live-result" id="onbLiveCheckResult" aria-live="polite">
                <span>연결 주소가 응답하는지 먼저 확인할 수 있어요.</span>
              </div>
              <button type="button" class="btn xs" id="btnOnbLiveCheck">${f4Icon('stethoscope', 13)} 연결 확인</button>
            </div>

            <div style="display:flex;align-items:center;justify-content:space-between;gap:6px;flex-wrap:wrap">
              <span class="onb-config-hint" id="onbMcpConfigPathHint" style="flex:1;margin:0">
                <span>설정 파일: <code id="onbMcpConfigPathVal">${esc(MCP_CLIENTS.claude.configPath)}</code></span>
              </span>
              <button type="button" class="btn xs" id="btnDownloadMcpJson" aria-label="설정 JSON 파일 저장">${f4Icon('file', 12)} JSON 저장</button>
              <button type="button" class="btn xs" id="btnReissueMcpToken">새 명령 발급</button>
            </div>

            <div class="onb-prompt-card">
              <div style="display:flex;align-items:center;justify-content:space-between;gap:6px;flex-wrap:wrap">
                <span class="f-label" style="margin:0">연결 직후 붙여넣을 첫 지시문</span>
                <button type="button" class="btn xs" id="btnCopyMcpFirstPrompt" aria-label="첫 지시문 복사">복사</button>
              </div>
              <pre><code id="onbMcpFirstPrompt">${esc(FIRST_AGENT_PROMPT)}</code></pre>
            </div>

            <div class="onb-meta-line">
              <span id="onbMcpEndpoint"></span>
              <span class="badge cyan tabular-nums" id="onbMcpToolCount">도구 21종 활성</span>
              <div style="display:flex;align-items:center;justify-content:space-between;gap:6px;flex-wrap:wrap;width:100%">
                <span id="onbMcpFingerprint"></span>
                <button type="button" class="btn xs ghost" id="btnCopyMcpFp" aria-label="지문 복사">지문 복사</button>
              </div>
            </div>

            <div class="f-group">
              <span class="f-label">직접 연결 확인 (curl)</span>
              <div class="onb-cmd-row">
                <code id="onbMcpCurlProbe"></code>
                <button type="button" class="btn xs" id="btnCopyMcpCurl" aria-label="curl 명령 복사">복사</button>
              </div>
            </div>
            <div class="onb-tools-grid" id="onbMcpToolList" aria-label="활성 도구 목록"></div>
          </div>
        </details>
      </section>

      <section class="onb-panel" id="panelOnbInstaller" role="tabpanel" aria-labelledby="tabOnbInstaller" hidden>
        <div class="f-group">
          <span class="f-label" id="onbOsSegLabel">대상 운영체제 (OS 자동 감지됨)</span>
          <div class="os-seg" id="onbOsSeg" role="group" aria-labelledby="onbOsSegLabel">
            <button type="button" class="os-seg-btn ${selectedOs === 'macos' ? 'active' : ''}" data-os="macos" data-inst-os="macos" aria-pressed="${selectedOs === 'macos' ? 'true' : 'false'}"><span aria-hidden="true">${f4Icon('apple', 14)}</span> macOS (launchd)</button>
            <button type="button" class="os-seg-btn ${selectedOs === 'linux' ? 'active' : ''}" data-os="linux" data-inst-os="linux" aria-pressed="${selectedOs === 'linux' ? 'true' : 'false'}"><span aria-hidden="true">${f4Icon('linux', 14)}</span> Linux (systemd)</button>
            <button type="button" class="os-seg-btn ${selectedOs === 'windows' ? 'active' : ''}" data-os="windows" data-inst-os="windows" aria-pressed="${selectedOs === 'windows' ? 'true' : 'false'}"><span aria-hidden="true">${f4Icon('windows', 14)}</span> Windows (작업 스케줄러)</button>
          </div>
        </div>

        <div class="field-grid">
          <div class="f-group">
            <label for="onbDisplayName">컴퓨터 이름 (선택)</label>
            <input id="onbDisplayName" type="text" placeholder="예: linux-worker" autocomplete="off">
          </div>
          <div class="f-group">
            <label for="onbTeamdUrl">teamd 접속 URL</label>
            <input id="onbTeamdUrl" type="url" value="${esc(defaultTeamdUrl)}" placeholder="https://team.example.com" autocomplete="off"${initialLoopback ? ' aria-describedby="onbInstLoopbackWarn"' : ''}>
          </div>
          <div class="f-group full">
            <span class="muted" style="font-size:10.5px">원격 서버는 Tailscale, HTTPS 도메인, 또는 SSH 터널(<code>http://127.0.0.1:18787</code>)을 입력할 수 있습니다.</span>
          </div>
        </div>

        <div class="onb-guard-bar" id="onbInstLoopbackWarn" role="alert"${initialLoopback ? '' : ' hidden'}>
          <div><b>${f4Icon('warn', 13)} 다른 컴퓨터에서는 이 주소로 연결할 수 없어요:</b> 지금 주소는 내 컴퓨터 전용(<code>127.0.0.1</code> / <code>localhost</code>)입니다. 다른 컴퓨터에서 붙이려면 위 접속 URL에 외부 주소(Tailscale IP·HTTPS 도메인)를 입력하거나 <button type="button" class="ob-link-btn" data-onb-go-public-url>팀원·장치 화면에서 외부 주소를 먼저 설정</button>해 주세요.</div>
        </div>

        <div class="onb-relay-box">
          <div class="onb-relay-toggle">
            <label for="chkOnbRelayAutoFill">
              <input type="checkbox" id="chkOnbRelayAutoFill">
              <span>${f4Icon('lock', 13)} Blind E2EE Relay 자동 채움 (<code>PEERS_RELAY_*</code>)</span>
            </label>
            <span class="badge ${state.healthSnap?.relay?.connected ? 'ok' : ''}" id="onbRelayStatePill">
              ${state.healthSnap?.relay ? (state.healthSnap.relay.connected ? '릴레이 활성' : '릴레이 대기') : '미사용 (로컬/직접)'}
            </span>
          </div>
          <div id="onbRelayFlagsWrap" hidden style="display:flex;flex-direction:column;gap:6px">
            <span class="muted" style="font-size:10.5px" id="onbRelayHintTxt">
              ${state.healthSnap?.relay ? '현재 teamd /health에서 감지한 E2EE 릴레이 파라미터가 자동 채워졌습니다.' : '현재 teamd에 릴레이가 연결되지 않아 예시 값을 표시합니다. 호스트에서 --relay-url 활성화 후 재확인하세요.'}
            </span>
            <div class="onb-snippet-box">
              <pre><code id="onbRelayFlagsCode">${esc(buildRelayFlagsText())}</code></pre>
              <button type="button" class="btn xs" id="btnCopyRelayFlags" aria-label="PEERS_RELAY 환경변수 복사">복사</button>
            </div>
          </div>
        </div>

        <button type="button" class="btn primary" id="btnIssueEnrollToken">1회용 연결 코드 발급 &amp; 설치 파일 준비</button>
        <p class="onb-status" id="onbInstallerStatus" aria-live="polite" hidden></p>

        <div class="onb-result" id="onbResultBox" aria-live="polite" hidden>
          <div style="display:flex;align-items:center;justify-content:space-between;gap:8px;flex-wrap:wrap">
            <span class="badge ok">30분 유효 · 1회용 자동 등록 코드 발급됨</span>
            <span class="mono muted" id="onbCodeLabel" style="font-size:10.5px"></span>
          </div>
          <a class="btn emerald" id="onbDownloadLink" href="#" download>${f4Icon('file', 12)} 설치 파일 내려받기</a>
          <div class="f-group">
            <span class="f-label">1줄 실행 명령어</span>
            <div class="kdx-term-card">
              <div class="kdx-term-bar">
                <span class="kdx-term-dots" aria-hidden="true"><span></span><span></span><span></span></span>
                <span>Terminal · 1-Line Auto Enroll</span>
              </div>
              <div class="kdx-term-body">
                <code id="onbOneLiner"></code>
                <button type="button" class="btn xs" id="btnCopyOneLiner" aria-label="1줄 실행 명령어 복사">복사</button>
              </div>
            </div>
          </div>
          <div class="f-group">
            <span class="f-label">보안 공유 링크 (<code>#fragment</code> 전용 · 프록시/서버 로그 미기록)</span>
            <div class="onb-cmd-row">
              <code id="onbFragLink"></code>
              <button type="button" class="btn xs" id="btnCopyFragLink" aria-label="보안 공유 링크 복사">링크 복사</button>
            </div>
            <div style="display:flex;align-items:center;justify-content:space-between;gap:6px;flex-wrap:wrap;margin-top:2px">
              <span class="mono muted" id="onbFingerprint" style="font-size:10px"></span>
              <button type="button" class="btn xs ghost" id="btnCopyInstFp" aria-label="연결 코드 SHA-256 지문 복사">지문 복사</button>
            </div>
          </div>
          <div class="onb-steps">
            <div class="onb-step"><b>① 내려받기</b>설치 스크립트 또는 1줄 명령 준비</div>
            <div class="onb-step"><b>② 실행</b>호스트명·OS 자동 감지 및 자동 등록 + 상시 서비스 설치</div>
            <div class="onb-step"><b>③ 자동 출현</b>토폴로지에 실시간 자동 출현</div>
          </div>
        </div>

        <details class="onb-adv">
          <summary>고급: 수동 컴퓨터 등록 (직접 Host ID/토큰 발급)</summary>
          <div class="field-grid" style="margin-top:10px">
            <div class="f-group"><label for="mdHost">Host ID</label><input id="mdHost" type="text" placeholder="예: win-gpu" autocomplete="off"></div>
            <div class="f-group"><label for="mdName">표시명</label><input id="mdName" type="text" placeholder="예: Windows GPU" autocomplete="off"></div>
            <div class="f-group full"><label for="mdIp">Tailscale IP</label><input id="mdIp" type="text" placeholder="100.x.x.x" autocomplete="off"></div>
          </div>
          <div style="margin-top:10px;display:flex;justify-content:flex-end">
            <button type="button" class="btn sm" id="btnManualDeviceAdd">수동 등록 &amp; 토큰 발급</button>
          </div>
        </details>
      </section>

      <span class="sr-only" id="onbCopyLive" aria-live="polite"></span>
    `, () => { closeModal(); }, false, null, { wide: true });

    const submitBtn = document.getElementById('btnSubmitModal');
    const cancelBtn = document.getElementById('btnCancelModal');
    if (submitBtn) submitBtn.hidden = true;
    if (cancelBtn) cancelBtn.textContent = '닫기';

    const copyLive = document.getElementById('onbCopyLive');

    function syncStepper() {
      const doneFlags = [
        stepState.named || stepState.issued,
        stepState.issued,
        stepState.copied,
        stepState.connected
      ];
      const activeIdx = doneFlags.findIndex(v => !v);
      document.querySelectorAll('#onbStepper [data-onb-st]').forEach((el, idx) => {
        const isDone = doneFlags[idx];
        const isAct = idx === activeIdx;
        el.classList.toggle('is-done', isDone);
        el.classList.toggle('is-active', !isDone && isAct);
        const ico = el.querySelector('span[aria-hidden="true"]');
        if (ico) ico.textContent = isDone ? '✓' : ['①', '②', '③', '④'][idx];
      });
    }

    function markTokenCopied() {
      tokenIssuedUncopied = false;
      stepState.copied = true;
      const g = document.getElementById('onbUncopiedGuard');
      if (g) g.hidden = true;
      syncStepper();
    }

    function checkHeartbeatMatch(devs) {
      if (!stepState.issued || stepState.connected || !Array.isArray(devs)) return;
      let matched = null;
      if (watchedHostId) {
        const d = devs.find(x => x.host_id === watchedHostId);
        if (d && !isDeviceRevoked(d) && (isDeviceOnline(d) || (d.last_seen_at && d.last_seen_at > (watchBaseline.get(d.host_id) || 0)))) {
          matched = d;
        }
      } else {
        matched = devs.find(d => {
          const prevSeen = watchBaseline.get(d.host_id);
          if (prevSeen === undefined) return true;
          return d.last_seen_at && d.last_seen_at > prevSeen;
        }) || null;
      }
      if (matched) {
        stepState.connected = true;
        stepState.copied = true;
        tokenIssuedUncopied = false;
        syncStepper();
        const rawDisp = String(matched.display_name || '').trim();
        const safeName = (rawDisp && !/^mcp-[a-f0-9-]+$/i.test(rawDisp)) ? rawDisp : '컴퓨터';
        const connMsg = `${safeName}${iGaKo(safeName)} 연결됐어요`;
        const banner = document.getElementById('onbHbBanner');
        const txt = document.getElementById('onbHbBannerTxt');
        const stBadge = document.getElementById('onbHbBannerState');
        const firstTaskBtn = document.getElementById('btnOnbFirstTask');
        if (banner) { banner.hidden = false; banner.classList.add('connected'); }
        if (txt) txt.textContent = connMsg;
        if (stBadge) stBadge.hidden = true;
        if (firstTaskBtn) {
          firstTaskBtn.hidden = false;
          firstTaskBtn.focus();
        }
        if (watchWaitHintTimer) { clearTimeout(watchWaitHintTimer); watchWaitHintTimer = null; }
        if (watchPollTimer) { clearInterval(watchPollTimer); watchPollTimer = null; }
        toast(connMsg, 'ok');
      }
    }

    function startFirstConnectionWatch(hostId) {
      watchedHostId = hostId || '';
      watchBaseline = new Map((state.devices || []).map(d => [d.host_id, Number(d.last_seen_at || 0)]));
      const banner = document.getElementById('onbHbBanner');
      const txt = document.getElementById('onbHbBannerTxt');
      const stBadge = document.getElementById('onbHbBannerState');
      const firstTaskBtn = document.getElementById('btnOnbFirstTask');
      if (banner) { banner.hidden = false; banner.classList.remove('connected'); }
      if (txt) txt.textContent = '기다리는 중… 위 한 줄을 실행하면 여기에 바로 떠요.';
      if (stBadge) { stBadge.hidden = false; stBadge.className = 'badge cyan'; stBadge.textContent = '기다리는 중…'; }
      if (firstTaskBtn) firstTaskBtn.hidden = true;
      state._onDevicesUpdated = checkHeartbeatMatch;
      if (watchWaitHintTimer) { clearTimeout(watchWaitHintTimer); watchWaitHintTimer = null; }
      watchWaitHintTimer = setTimeout(() => {
        watchWaitHintTimer = null;
        if (stepState.connected) return;
        const b = document.getElementById('onbHbBanner');
        const t = document.getElementById('onbHbBannerTxt');
        const sb = document.getElementById('onbHbBannerState');
        if (b && b.isConnected) { b.hidden = false; b.classList.remove('connected'); }
        if (t && t.isConnected) t.textContent = "아직 소식이 없어요. '잘 안 되나요?'를 열어 주소를 확인해 주세요.";
        if (sb && sb.isConnected) { sb.hidden = false; sb.className = 'badge warn'; sb.textContent = '대기 지연'; }
      }, 60000);
      if (watchPollTimer) clearInterval(watchPollTimer);
      watchPollTimer = setInterval(async () => {
        if (stepState.connected) { clearInterval(watchPollTimer); watchPollTimer = null; return; }
        try {
          const r = await api('/api/devices');
          if (r && Array.isArray(r.devices)) {
            state.devices = r.devices;
            checkHeartbeatMatch(r.devices);
          }
        } catch {}
      }, 4000);
    }

    state._modalCleanup = () => {
      if (watchWaitHintTimer) { clearTimeout(watchWaitHintTimer); watchWaitHintTimer = null; }
      if (watchPollTimer) { clearInterval(watchPollTimer); watchPollTimer = null; }
      if (state._onDevicesUpdated === checkHeartbeatMatch) state._onDevicesUpdated = null;
    };

    state._modalBeforeClose = () => {
      if (tokenIssuedUncopied) {
        const g = document.getElementById('onbUncopiedGuard');
        if (g) {
          g.hidden = false;
          g.scrollIntoView({ block: 'nearest' });
          document.getElementById('btnOnbGuardStay')?.focus();
        }
        return false;
      }
      return true;
    };

    document.getElementById('btnOnbGuardStay')?.addEventListener('click', () => {
      const g = document.getElementById('onbUncopiedGuard');
      if (g) g.hidden = true;
      document.getElementById('btnCopyMcpSnippet')?.focus();
    });
    document.getElementById('btnOnbGuardClose')?.addEventListener('click', () => {
      tokenIssuedUncopied = false;
      closeModal(true);
    });

    const tabMcp = document.getElementById('tabOnbMcp');
    const tabInstaller = document.getElementById('tabOnbInstaller');
    const panelMcp = document.getElementById('panelOnbMcp');
    const panelInstaller = document.getElementById('panelOnbInstaller');
    const tabs = [tabMcp, tabInstaller].filter(Boolean);

    function activateOnbTab(targetTab, moveFocus = false) {
      const isMcp = targetTab === tabMcp;
      if (tabMcp) {
        tabMcp.setAttribute('aria-selected', isMcp ? 'true' : 'false');
        tabMcp.tabIndex = isMcp ? 0 : -1;
      }
      if (tabInstaller) {
        tabInstaller.setAttribute('aria-selected', isMcp ? 'false' : 'true');
        tabInstaller.tabIndex = isMcp ? -1 : 0;
      }
      if (panelMcp) panelMcp.hidden = !isMcp;
      if (panelInstaller) panelInstaller.hidden = isMcp;
      if (moveFocus && targetTab) targetTab.focus();
    }

    tabs.forEach((tab, idx) => {
      tab.addEventListener('click', () => activateOnbTab(tab, false));
      tab.addEventListener('keydown', ev => {
        let nextIdx = null;
        if (ev.key === 'ArrowRight') nextIdx = (idx + 1) % tabs.length;
        else if (ev.key === 'ArrowLeft') nextIdx = (idx - 1 + tabs.length) % tabs.length;
        else if (ev.key === 'Home') nextIdx = 0;
        else if (ev.key === 'End') nextIdx = tabs.length - 1;
        if (nextIdx !== null) {
          ev.preventDefault();
          activateOnbTab(tabs[nextIdx], true);
        }
      });
    });

    // Live Read-Only Reachability Self-Check (/health — ZERO DB writes)
    document.getElementById('btnOnbLiveCheck')?.addEventListener('click', async e => {
      const btn = e.currentTarget;
      const out = document.getElementById('onbLiveCheckResult');
      const isInst = panelInstaller && !panelInstaller.hidden;
      const rawUrl = ((isInst ? document.getElementById('onbTeamdUrl')?.value : document.getElementById('onbMcpTeamdUrl')?.value) || defaultTeamdUrl).trim();
      btn.disabled = true;
      btn.textContent = '점검 중...';
      try {
        const hs = await fetchHealthSnap(true);
        const isMixed = location.protocol === 'https:' && /^http:\/\//i.test(rawUrl);
        const isLoopback = isLoopbackUrl(rawUrl);
        let badgeCls = hs.ok ? 'ok' : 'danger';
        let badgeTxt = hs.ok ? `정상 ${hs.latencyMs}ms` : '연결 실패';
        let hint = hs.ok
          ? `teamd ${hs.engine || 'rust'}${hs.version ? ` v${hs.version}` : ''} 응답 완료`
          : `teamd /health 응답 실패 (${hs.error || '오프라인'})`;
        if (hs.ok && isMixed) {
          badgeCls = 'danger';
          badgeTxt = `혼합 콘텐츠 주의 (${hs.latencyMs}ms)`;
          hint = 'HTTPS 콘솔에서 HTTP URL을 사용하면 브라우저/클라이언트에서 차단될 수 있습니다. https:// 주소로 변경하세요.';
        } else if (hs.ok && isLoopback) {
          badgeCls = 'warn';
          badgeTxt = `로컬 전용 (${hs.latencyMs}ms)`;
          hint = '같은 PC에서는 정상 동작합니다. 다른 PC에서 연결하려면 Tailscale IP, HTTPS 도메인, 또는 Blind E2EE 릴레이를 사용하세요.';
        } else if (hs.ok && hs.relay) {
          hint += hs.relay.connected ? ' · E2EE 릴레이 연결됨' : ' · E2EE 릴레이 대기 중';
        }
        if (out) {
          out.innerHTML = `<span class="badge ${badgeCls}">${esc(badgeTxt)}</span><span>${esc(hint)}</span>`;
        }
        const rPill = document.getElementById('onbRelayStatePill');
        if (rPill) {
          rPill.className = `badge ${hs.relay?.connected ? 'ok' : ''}`;
          rPill.textContent = hs.relay ? (hs.relay.connected ? '릴레이 활성' : '릴레이 대기') : '미사용 (로컬/직접)';
        }
        const rCode = document.getElementById('onbRelayFlagsCode');
        if (rCode) rCode.textContent = buildRelayFlagsText();
      } finally {
        btn.disabled = false;
        btn.textContent = '연결 테스트';
      }
    });

    function renderMcpToolChips(rawTools) {
      const listEl = document.getElementById('onbMcpToolList');
      const countEl = document.getElementById('onbMcpToolCount');
      const sumEl = document.getElementById('onbMcpSummaryTools');
      const names = Array.isArray(rawTools) && rawTools.length > 0
        ? rawTools.map(t => (typeof t === 'string' ? t : (t && t.name ? String(t.name) : ''))).filter(Boolean)
        : DEFAULT_MCP_TOOLS;
      const finalNames = names.length > 0 ? names : DEFAULT_MCP_TOOLS;
      if (countEl) countEl.textContent = `도구 ${finalNames.length}종 활성`;
      if (sumEl) sumEl.textContent = String(finalNames.length);
      if (listEl) {
        listEl.textContent = '';
        finalNames.forEach(name => {
          const chip = document.createElement('span');
          chip.className = 'onb-tool-chip';
          chip.textContent = name;
          listEl.appendChild(chip);
        });
      }
    }

    function syncMcpSnippetView() {
      const meta = MCP_CLIENTS[selectedClient] || MCP_CLIENTS.claude;
      const headingEl = document.getElementById('onbMcpSnippetHeading');
      if (headingEl) headingEl.textContent = `2. 한 줄을 복사해 실행하세요 (${meta.label})`;
      const pathValEl = document.getElementById('onbMcpConfigPathVal');
      if (pathValEl) pathValEl.textContent = meta.configPath;
      const snippetEl = document.getElementById('onbMcpSnippet');
      const copyBtn = document.getElementById('btnCopyMcpSnippet');
      if (snippetEl && mcpIssued) {
        snippetEl.textContent = buildClientSnippet(selectedClient, mcpIssued);
        if (copyBtn) copyBtn.disabled = false;
      }
    }

    function setInlineStatus(elId, msg, kind) {
      const el = document.getElementById(elId);
      if (!el) return;
      el.className = `onb-status${kind ? ` ${kind}` : ''}`;
      el.textContent = msg || '';
      el.hidden = !msg;
      if (elId === 'onbMcpStatus') {
        const wrap = document.getElementById('onbMcpStatusWrap');
        if (wrap) wrap.hidden = !msg;
      }
    }

    renderMcpToolChips(DEFAULT_MCP_TOOLS);
    syncStepper();

    document.getElementById('btnOnbFirstTask')?.addEventListener('click', () => {
      tokenIssuedUncopied = false;
      closeModal(true);
      openAddTaskModal(null);
    });

    document.getElementById('onbMcpDisplayName')?.addEventListener('input', e => {
      stepState.named = Boolean(e.currentTarget.value.trim());
      syncStepper();
    });
    document.getElementById('onbDisplayName')?.addEventListener('input', e => {
      stepState.named = Boolean(e.currentTarget.value.trim());
      syncStepper();
    });

    let mcpIdemKey = makeIdempotencyKey();
    let mcpIssuePromise = null;

    async function ensureMcpIssued(force = false) {
      if (mcpIssued && !force) {
        syncMcpSnippetView();
        return mcpIssued;
      }
      if (mcpIssuePromise) return mcpIssuePromise;
      const displayName = (document.getElementById('onbMcpDisplayName')?.value || '').trim();
      const teamdUrl = (document.getElementById('onbMcpTeamdUrl')?.value || '').trim();
      const snippetEl = document.getElementById('onbMcpSnippet');
      const copyBtn = document.getElementById('btnCopyMcpSnippet');
      const issuedBadge = document.getElementById('onbMcpIssuedBadge');
      if (snippetEl && !mcpIssued) snippetEl.textContent = '명령을 준비하는 중…';
      if (copyBtn) copyBtn.disabled = true;
      setInlineStatus('onbMcpStatus', '', '');
      mcpIssuePromise = (async () => {
        try {
          const r = await api('/api/devices/mcp-token', {
            method: 'POST',
            headers: idempotencyHeaders(mcpIdemKey),
            body: JSON.stringify({
              display_name: displayName || undefined,
              teamd_url: teamdUrl || undefined
            })
          });
          if (!document.getElementById('onbMcpSnippet')) return null;
          mcpIdemKey = makeIdempotencyKey();
          mcpIssued = r || {};
          tokenIssuedUncopied = true;
          stepState.named = true;
          stepState.issued = true;
          stepState.copied = false;
          stepState.connected = false;
          syncStepper();
          if (issuedBadge) issuedBadge.hidden = false;
          renderMcpToolChips(r.tools);
          syncMcpSnippetView();
          const epEl = document.getElementById('onbMcpEndpoint');
          if (epEl) epEl.textContent = r.mcp_url ? `주소: ${r.mcp_url}` : '';
          const fpEl = document.getElementById('onbMcpFingerprint');
          if (fpEl) fpEl.textContent = await formatCodeFingerprint(r.token || '', r.mcp_url || teamdUrl || defaultTeamdUrl);
          const curlEl = document.getElementById('onbMcpCurlProbe');
          if (curlEl) curlEl.textContent = (r.snippets && r.snippets.curl_probe) ? r.snippets.curl_probe : '';
          startFirstConnectionWatch(r.host_id || '');
          refreshAll().catch(() => {});
          return mcpIssued;
        } catch (err) {
          const msg = (err && err.message) ? err.message : '연결 명령을 준비하지 못했어요.';
          if (snippetEl && !mcpIssued) snippetEl.textContent = '명령을 불러오지 못했어요. 아래 다시 시도를 눌러 주세요.';
          setInlineStatus('onbMcpStatus', msg, 'err');
          return null;
        } finally {
          mcpIssuePromise = null;
        }
      })();
      return mcpIssuePromise;
    }

    document.querySelectorAll('#onbMcpPresetSeg [data-mcp-client]').forEach(btn => {
      btn.addEventListener('click', () => {
        selectedClient = btn.dataset.mcpClient || 'claude';
        document.querySelectorAll('#onbMcpPresetSeg [data-mcp-client]').forEach(b => {
          const active = b === btn;
          b.classList.toggle('active', active);
          b.setAttribute('aria-pressed', active ? 'true' : 'false');
        });
        syncMcpSnippetView();
        ensureMcpIssued(false);
      });
    });

    document.getElementById('btnIssueMcpToken')?.addEventListener('click', () => ensureMcpIssued(true));
    document.getElementById('btnReissueMcpToken')?.addEventListener('click', () => ensureMcpIssued(true));

    requestAnimationFrame(() => {
      const pMcp = document.getElementById('panelOnbMcp');
      if (pMcp && !pMcp.hidden && pMcp.isConnected) {
        ensureMcpIssued(false);
      }
    });

    function syncLoopbackWarning(inpId, warnId, baseDescribedBy) {
      const inp = document.getElementById(inpId);
      const warn = document.getElementById(warnId);
      if (!inp || !warn) return;
      const loop = isLoopbackUrl(inp.value.trim());
      warn.hidden = !loop;
      const ids = [];
      if (baseDescribedBy) ids.push(baseDescribedBy);
      if (loop) ids.push(warnId);
      if (ids.length) inp.setAttribute('aria-describedby', ids.join(' '));
      else inp.removeAttribute('aria-describedby');
    }

    document.querySelectorAll('[data-onb-go-public-url]').forEach(btn => {
      btn.addEventListener('click', () => {
        if (closeModal(false) !== false) switchTab('devices');
      });
    });

    document.getElementById('onbMcpTeamdUrl')?.addEventListener('input', e => {
      const inp = e.currentTarget;
      const v = inp.value.trim();
      const bad = Boolean(v) && !/^https?:\/\/\S+/i.test(v);
      inp.setAttribute('aria-invalid', bad ? 'true' : 'false');
      const hint = document.getElementById('onbMcpUrlHint');
      if (hint) {
        hint.textContent = bad ? 'URL은 http:// 또는 https:// 로 시작해야 합니다.' : 'http:// 또는 https:// 로 시작하는 접속 주소를 입력하세요.';
        hint.style.color = bad ? 'var(--red)' : '';
      }
      syncLoopbackWarning('onbMcpTeamdUrl', 'onbMcpLoopbackWarn', 'onbMcpUrlHint');
    });

    document.getElementById('onbTeamdUrl')?.addEventListener('input', () => {
      syncLoopbackWarning('onbTeamdUrl', 'onbInstLoopbackWarn', '');
    });

    document.getElementById('btnCopyMcpSnippet').addEventListener('click', async e => {
      const ok = await copyWithFeedback(document.getElementById('onbMcpSnippet').textContent, e.currentTarget, copyLive, 'MCP 설정 스니펫이 복사되었습니다.');
      if (ok) markTokenCopied();
    });

    document.getElementById('btnDownloadMcpJson')?.addEventListener('click', () => {
      if (!mcpIssued) return;
      const ep = mcpIssued.mcp_url || `${(document.getElementById('onbMcpTeamdUrl')?.value || defaultTeamdUrl).replace(/\/$/, '')}/mcp`;
      const tok = mcpIssued.token || '';
      const cfg = selectedClient === 'windsurf'
        ? { mcpServers: { 'peers-team': { serverUrl: ep, headers: { Authorization: `Bearer ${tok}` } } } }
        : { mcpServers: { 'peers-team': { type: 'http', url: ep, headers: { Authorization: `Bearer ${tok}` } } } };
      const blob = new Blob([JSON.stringify(cfg, null, 2) + '\n'], { type: 'application/json' });
      const url = URL.createObjectURL(blob);
      const a = document.createElement('a');
      a.href = url;
      a.download = 'peers-team-mcp.json';
      document.body.appendChild(a);
      a.click();
      a.remove();
      setTimeout(() => URL.revokeObjectURL(url), 1000);
      markTokenCopied();
      if (copyLive) copyLive.textContent = 'peers-team-mcp.json 설정 파일이 다운로드되었습니다.';
      toast('peers-team-mcp.json 다운로드가 시작되었습니다.', 'ok');
    });

    document.getElementById('btnCopyMcpFirstPrompt')?.addEventListener('click', e => {
      copyWithFeedback(FIRST_AGENT_PROMPT, e.currentTarget, copyLive, '첫 에이전트 지시 프롬프트가 복사되었습니다.');
    });

    document.getElementById('btnCopyMcpFp')?.addEventListener('click', e => {
      copyWithFeedback(document.getElementById('onbMcpFingerprint')?.textContent, e.currentTarget, copyLive, 'SHA-256 지문이 복사되었습니다.');
    });

    document.getElementById('btnCopyMcpCurl').addEventListener('click', e => {
      copyWithFeedback(document.getElementById('onbMcpCurlProbe').textContent, e.currentTarget, copyLive, 'curl 연결 테스트 명령이 복사되었습니다.');
    });

    document.querySelectorAll('#onbOsSeg .os-seg-btn').forEach(btn => {
      btn.addEventListener('click', () => {
        selectedOs = btn.dataset.instOs || btn.dataset.os || 'macos';
        document.querySelectorAll('#onbOsSeg .os-seg-btn').forEach(b => {
          const active = b === btn;
          b.classList.toggle('active', active);
          b.setAttribute('aria-pressed', active ? 'true' : 'false');
        });
        const rCode = document.getElementById('onbRelayFlagsCode');
        if (rCode) rCode.textContent = buildRelayFlagsText();
      });
    });

    document.getElementById('chkOnbRelayAutoFill')?.addEventListener('change', async e => {
      const checked = e.currentTarget.checked;
      const wrap = document.getElementById('onbRelayFlagsWrap');
      if (wrap) wrap.hidden = !checked;
      if (checked) {
        await fetchHealthSnap(false);
        const rCode = document.getElementById('onbRelayFlagsCode');
        if (rCode) rCode.textContent = buildRelayFlagsText();
        const rPill = document.getElementById('onbRelayStatePill');
        if (rPill) {
          rPill.className = `badge ${state.healthSnap?.relay?.connected ? 'ok' : ''}`;
          rPill.textContent = state.healthSnap?.relay ? (state.healthSnap.relay.connected ? '릴레이 활성' : '릴레이 대기') : '미사용 (로컬/직접)';
        }
      }
    });

    document.getElementById('btnCopyRelayFlags')?.addEventListener('click', e => {
      copyWithFeedback(document.getElementById('onbRelayFlagsCode')?.textContent, e.currentTarget, copyLive, 'Blind E2EE Relay 환경변수가 복사되었습니다.');
    });

    let enrollIdemKey = makeIdempotencyKey();
    document.getElementById('btnIssueEnrollToken').addEventListener('click', async () => {
      const btn = document.getElementById('btnIssueEnrollToken');
      const displayName = document.getElementById('onbDisplayName').value.trim();
      const teamdUrl = document.getElementById('onbTeamdUrl').value.trim();
      setInlineStatus('onbInstallerStatus', '', '');
      await runWithSubmitGuard(btn, async () => {
        try {
          const r = await api('/api/devices/enroll-token', {
            method: 'POST',
            headers: idempotencyHeaders(enrollIdemKey),
            body: JSON.stringify({
              os: selectedOs,
              display_name: displayName || undefined,
              teamd_url: teamdUrl || undefined
            })
          });
          enrollIdemKey = makeIdempotencyKey();
          tokenIssuedUncopied = true;
          stepState.named = true;
          stepState.issued = true;
          stepState.copied = false;
          stepState.connected = false;
          syncStepper();
          document.getElementById('onbCodeLabel').textContent = r.code ? `코드: ${r.code}` : '';
          const dl = document.getElementById('onbDownloadLink');
          dl.href = `${API_BASE}${r.installer_url}`;
          document.getElementById('onbOneLiner').textContent = r.one_liner || '';
          const fragParams = new URLSearchParams({ os: selectedOs, c: r.code || '', u: teamdUrl || defaultTeamdUrl });
          const fragUrl = `${location.origin}${location.pathname}#enroll=${encodeURIComponent(fragParams.toString())}`;
          const fragEl = document.getElementById('onbFragLink');
          if (fragEl) fragEl.textContent = fragUrl;
          const fpEl = document.getElementById('onbFingerprint');
          if (fpEl) fpEl.textContent = await formatCodeFingerprint(r.code || '', teamdUrl || defaultTeamdUrl);
          document.getElementById('onbResultBox').hidden = false;
          startFirstConnectionWatch('');
          toast('1회용 연결 코드가 발급되었습니다.', 'ok');
        } catch (err) {
          const msg = (err && err.message) ? err.message : '연결 코드 발급에 실패했습니다.';
          setInlineStatus('onbInstallerStatus', msg, 'err');
          toast(msg, 'err');
        }
      }, { busyLabel: '발급하는 중…' });
    });

    document.getElementById('onbDownloadLink')?.addEventListener('click', () => markTokenCopied());

    document.getElementById('btnCopyOneLiner').addEventListener('click', async e => {
      const ok = await copyWithFeedback(document.getElementById('onbOneLiner').textContent, e.currentTarget, copyLive, '1줄 설치 명령어가 복사되었습니다.');
      if (ok) markTokenCopied();
    });

    document.getElementById('btnCopyFragLink')?.addEventListener('click', async e => {
      const ok = await copyWithFeedback(document.getElementById('onbFragLink')?.textContent, e.currentTarget, copyLive, '#fragment 보안 공유 링크가 복사되었습니다.');
      if (ok) markTokenCopied();
    });

    document.getElementById('btnCopyInstFp')?.addEventListener('click', e => {
      copyWithFeedback(document.getElementById('onbFingerprint')?.textContent, e.currentTarget, copyLive, '연결 코드 SHA-256 지문이 복사되었습니다.');
    });

    let manualDevIdemKey = makeIdempotencyKey();
    document.getElementById('btnManualDeviceAdd').addEventListener('click', async e => {
      const btn = e.currentTarget;
      const hostId = document.getElementById('mdHost').value.trim();
      const displayName = document.getElementById('mdName').value.trim();
      const tailscaleIp = document.getElementById('mdIp').value.trim();
      if (!hostId || !displayName) {
        setInlineStatus('onbInstallerStatus', 'Host ID와 표시명을 입력하세요.', 'err');
        return toast('Host ID와 표시명을 입력하세요.', 'err');
      }
      setInlineStatus('onbInstallerStatus', '', '');
      await runWithSubmitGuard(btn, async () => {
        try {
          const r = await api('/api/devices', {
            method: 'POST',
            headers: idempotencyHeaders(manualDevIdemKey),
            body: JSON.stringify({
              host_id: hostId,
              display_name: displayName,
              tailscale_ip: tailscaleIp || undefined
            })
          });
          manualDevIdemKey = makeIdempotencyKey();
          tokenIssuedUncopied = false;
          closeModal(true);
          showTokenModal(r.host_id, r.token);
          await refreshAll();
        } catch (err) {
          const msg = (err && err.message) ? err.message : '수동 등록에 실패했습니다.';
          setInlineStatus('onbInstallerStatus', msg, 'err');
          toast(msg, 'err');
        }
      }, { busyLabel: '등록하는 중…' });
    });

    if (tabMcp) tabMcp.focus();
  }

  // =========================================================
  // ONB-R09: 인앱 빠른 매뉴얼 · 자가 진단 Doctor 모달
  // =========================================================
  function openGuideModal(initialTab = 'quickstart') {
    const validTabs = ['quickstart', 'mcp', 'glossary', 'doctor'];
    let activeTab = validTabs.includes(initialTab) ? initialTab : 'quickstart';
    const obModel = computeOnboardingModel();
    const MCP_TOOLS_DOC = [
      { name: 'team_overview', desc: '현재 프로젝트·목표·할일 수·확인할 일 요약 조회' },
      { name: 'list_tasks', desc: '프로젝트·목표·영역·상태별 할일 목록과 상세 설계·완료 기준 조회' },
      { name: 'next_task', desc: '바로 시작할 수 있는 할일·확인할 일·최근 결정 조회' },
      { name: 'claim_task', desc: '할일 수임 및 상태 바꾸기(하는 중/검증 기다림/막힘). 끝남은 검증과 병합, 또는 사람만 가능' },
      { name: 'create_task', desc: '설명·설계·이슈·완료 기준 체크리스트를 포함한 새 할일 생성' },
      { name: 'update_task', desc: '할일 상세·설계/이슈 링크·완료 기준 체크리스트 수정과 완료 체크' },
      { name: 'log_task_entry', desc: '진행 기록·코멘트·막힌 까닭·결정 메모를 타임라인에 기록' },
      { name: 'get_task_timeline', desc: '할일 이력·상태 변경 기록·검증 증빙 타임라인 조회' },
      { name: 'list_area_commits', desc: '영역·브랜치별 최근 커밋·PR 변경 파일·개별 CI 체크 조회' },
      { name: 'update_area', desc: '영역 역할 설명(description) 갱신(범위·컴퓨터 변경은 사람 확인)' },
      { name: 'update_project', desc: '프로젝트 구조화 요약([개요]/[작품]/[신청 ID])·배포 URL 갱신(관리 설정은 사람 확인)' },
      { name: 'list_project_members', desc: '현재 프로젝트 참여자·담당 영역·역할 로스터 조회' },
      { name: 'assign_project_member', desc: '프로젝트 참여자 역할·담당 영역·메모 배정 또는 해제' },
      { name: 'heartbeat', desc: '에이전트·컴퓨터 온라인 신호 및 할일 수임 갱신' },
      { name: 'submit_evidence', desc: '독립 검증 6단계 증빙(checked_commands·artifacts·merge_danger) 제출' },
      { name: 'open_decision', desc: '사람 확인이 필요한 결정·늦어질 수 있음·막힘 카드 개설' },
      { name: 'update_decision', desc: '결정 카드의 질문·맥락·선택지·추천·대기 상태 갱신(해결은 사람 확인)' },
      { name: 'check_decisions', desc: '확인할 일·결정·질문 카드 답변 상태 확인' },
      { name: 'ask_user_question', desc: '사람에게 구조화된 선택지/질문 카드 전송 및 답변 대기' },
      { name: 'gateway_list_connections', desc: '중앙 MCP 게이트웨이 업스트림 연결 및 3계층 ACL 요약 조회' },
      { name: 'gateway_call_tool', desc: '3계층 ACL 검증 후 중앙 게이트웨이 경유 업스트림 MCP 도구 호출' }
    ];
    const GLOSSARY_ITEMS = [
      { term: '영역 (Area)', desc: '여러 에이전트가 충돌 없이 함께 일할 수 있도록 파일 경로(glob)와 브랜치 담당을 나눈 경계예요.' },
      { term: '리스 (Lease)', desc: '에이전트가 할일을 맡을 때 부여되는 시간 제한이에요. 신호가 끊기면 자동으로 회수돼요.' },
      { term: '증빙 (Evidence)', desc: '할일을 끝내기 전 제출하는 테스트 출력, 검증 통과 기록, PR 링크 같은 근거예요.' },
      { term: '결정 기록', desc: '구조·보안·정책 합의 사항을 결정에서 확정해 남기고 관련 에이전트에 알리는 기록이에요.' },
      { term: '승인 필수 변경', desc: 'DB 스키마 변경, 권한/보안 정책, 프로덕션 배포 등 되돌리기 어려운 변경입니다. 반드시 사람 승인을 거칩니다.' },
      { term: 'Blind E2EE Relay', desc: '릴레이 서버가 내용을 복호화할 수 없는 종단간 암호화(E2EE) 아웃바운드 터널로 원격 머신을 안전하게 잇습니다.' },
      { term: 'Outbox', desc: '설치형 리포터가 네트워크 단절 중 발생한 하트비트·증빙 이벤트를 로컬에 보관했다가 재연결 시 자동 재전송하는 큐입니다.' }
    ];
    const TROUBLESHOOT_ITEMS = [
      {
        title: '에이전트가 연결 안 돼요',
        cause: 'teamd 접속 URL이 다르거나 방화벽·토큰 오타로 /health 또는 /mcp 호출이 실패한 경우입니다.',
        fix: '먼저 아래 명령으로 서버 생존 여부를 확인한 뒤, 연결 모달의 [실시간 연결 점검]으로 URL을 검증하세요.',
        cmd: 'curl -fsS http://127.0.0.1:8787/health'
      },
      {
        title: '401 로그인 반복',
        cause: '세션 쿠키가 만료되었거나 auth_mode(ID/PW · Cloudflare Access) 설정이 변경된 상태입니다.',
        fix: '호스트에서 로컬 인증 상태와 doctors 진단을 확인하고 필요 시 ./scripts/set-auth.sh로 비밀번호를 재설정하세요.',
        cmd: './scripts/peers-doctor.sh --json'
      },
      {
        title: 'SSE 실시간 끊김',
        cause: '리버스 프록시(Nginx/Caddy/Cloudflare)가 text/event-stream 응답을 버퍼링하거나 짧은 타임아웃으로 끊는 경우입니다.',
        fix: '프록시에서 X-Accel-Buffering: no 및 긴 read timeout을 설정하고 스트림 응답을 직접 점검하세요.',
        cmd: 'curl -N -H "Accept: text/event-stream" http://127.0.0.1:8787/api/team/stream'
      },
      {
        title: 'Windows PowerShell 명령 오류',
        cause: 'PowerShell 기본 실행 정책(Restricted)이 스크립트 실행을 차단하거나 별칭 curl이 Invoke-WebRequest로 매핑된 경우입니다.',
        fix: 'ExecutionPolicy Bypass 플래그를 명시해 설치 스크립트를 실행하거나 무설치 MCP JSON 설정을 사용하세요.',
        cmd: 'powershell -ExecutionPolicy Bypass -File .\\scripts\\install.ps1 -DryRun'
      },
      {
        title: 'Cloudflare Access /mcp 차단',
        cause: '브라우저용 로그인 정책이 /mcp 엔드포인트까지 가로채 에이전트 Bearer 요청이 HTML 로그인 페이지로 리다이렉트된 경우입니다.',
        fix: 'Cloudflare Access에서 /mcp 경로에 Service Token 또는 Bypass 규칙을 적용하고 Bearer 인증으로 보호하세요.',
        cmd: 'curl -fsS -X POST http://127.0.0.1:8787/mcp -H "Content-Type: application/json" -d \'{"jsonrpc":"2.0","id":1,"method":"tools/list"}\''
      }
    ];

    function buildDoctorChecks() {
      const hs = state.healthSnap;
      const devs = state.devices || [];
      const devCounts = summarizeDevicePresence(devs);
      const onlineDevs = devCounts.online;
      const areas = state.areas || [];
      const approvedAreas = areas.filter(a => a.status === 'approved' || a.approved_by).length;
      let lsOk = true;
      let ptKeyCount = 0;
      try {
        localStorage.setItem('pt.__probe__', '1');
        localStorage.removeItem('pt.__probe__');
        ptKeyCount = Object.keys(localStorage).filter(k => k.startsWith('pt.')).length;
      } catch {
        lsOk = false;
      }
      const authMode = state.auth?.auth_mode || 'none';
      const rel = hs && hs.relay ? hs.relay : null;
      return [
        {
          id: 'health',
          name: 'API 서버 (/health)',
          status: hs ? (hs.ok ? 'ok' : 'danger') : 'warn',
          badge: hs ? (hs.ok ? `정상 · ${hs.latencyMs}ms` : '오프라인') : '점검 중',
          detail: hs ? (hs.ok ? `엔진: ${hs.engine || 'rust'}${hs.version ? ` v${hs.version}` : ''}` : `오류: ${hs.error || '응답 없음'}`) : '상태를 불러오는 중입니다.'
        },
        {
          id: 'sse',
          name: 'SSE 실시간 스트림',
          status: state.sseConnected ? 'ok' : 'warn',
          badge: state.sseConnected ? 'LIVE 연결됨' : 'HTTP 폴링',
          detail: state.sseConnected ? '실시간 이벤트 브로드캐스트가 정상 수신되고 있습니다.' : 'SSE 연결이 비활성 상태입니다. 프록시 버퍼링 또는 네트워크를 확인하세요.'
        },
        {
          id: 'auth',
          name: '콘솔 인증 모드',
          status: authMode === 'none' ? 'warn' : 'ok',
          badge: authMode === 'none' ? '로컬 무인증' : `보호됨 (${authMode})`,
          detail: authMode === 'none' ? '로컬 개발 모드입니다. 외부 공개 전 ./scripts/set-auth.sh로 인증을 켜세요.' : `인증 공급자: ${state.auth?.provider || authMode}`
        },
        {
          id: 'relay',
          name: 'Blind E2EE 릴레이',
          status: rel ? (rel.connected ? 'ok' : 'warn') : 'info',
          badge: rel ? (rel.connected ? '연결됨' : '연결 대기') : '미사용',
          detail: rel ? '호스트 아웃바운드 E2EE 릴레이가 구성되어 있습니다.' : '로컬/Tailscale 직접 연결 모드입니다. NAT/방화벽 너머 연결 시 --relay-url을 사용하세요.'
        },
        {
          id: 'devices',
          name: '온라인 컴퓨터 / 에이전트',
          status: onlineDevs > 0 ? (devCounts.quiet > 0 ? 'warn' : 'ok') : 'warn',
          badge: `${onlineDevs} / ${devCounts.total} 온라인${devCounts.quiet > 0 ? ` · 신호 없음 ${devCounts.quiet}` : ''}`,
          detail: onlineDevs > 0 ? (devCounts.quiet > 0 ? `신호가 있는 컴퓨터 ${onlineDevs}대, 신호 없음 ${devCounts.quiet}대가 있어요.` : '신호를 보내는 컴퓨터가 연결돼 있어요.') : '연결된 온라인 컴퓨터가 없어요. 무설치 MCP로 첫 에이전트를 연결하세요.'
        },
        {
          id: 'areas',
          name: '승인된 영역(Area) 경계',
          status: approvedAreas > 0 ? 'ok' : 'warn',
          badge: `${approvedAreas} / ${areas.length} 승인`,
          detail: approvedAreas > 0 ? '충돌 방지 파일 경로 경계가 승인되어 있습니다.' : '승인된 영역이 없습니다. Ctrl+K › 영역 모두 보기에서 경계를 승인하세요.'
        },
        {
          id: 'storage',
          name: '브라우저 LocalStorage 상태',
          status: lsOk ? 'ok' : 'danger',
          badge: lsOk ? `정상 (${ptKeyCount}키)` : '사용 불가',
          detail: lsOk ? '테마·밀도·온보딩 진행 상태 저장이 정상 동작합니다.' : '시크릿 모드 또는 브라우저 정책으로 LocalStorage가 차단되었습니다.'
        }
      ];
    }

    function renderDoctorRowsHtml() {
      const checks = buildDoctorChecks();
      return checks.map(c => `
        <div class="doc-check-row" data-doc-check="${esc(c.id)}" data-doc-status="${esc(c.status)}">
          <div class="doc-check-main">
            <b>${esc(c.name)}</b>
            <span>${esc(c.detail)}</span>
          </div>
          <span class="badge ${c.status === 'info' ? 'cyan' : c.status}">${esc(c.badge)}</span>
        </div>
      `).join('');
    }

    function buildRedactedDiagnosticReport() {
      const checks = buildDoctorChecks();
      const hostClass = (location.hostname === '127.0.0.1' || location.hostname === 'localhost') ? 'localhost' : '<redacted-host>';
      const lines = [
        '# peers-team In-App Doctor Report (Redacted)',
        `- Timestamp: ${new Date().toISOString()}`,
        `- Origin Class: ${location.protocol}//${hostClass}`,
        `- Theme/Layout: ${document.documentElement.dataset.theme || 'light'} / ${state.layoutMode}`,
        `- Projects: ${(state.projects || []).length} | Tasks: ${(state.tasks || []).length} | Areas: ${(state.areas || []).length}`,
        '',
        '## Checks',
        ...checks.map(c => `- [${c.status.toUpperCase()}] ${c.name}: ${c.badge} — ${c.detail}`)
      ];
      return lines.join('\n')
        .replace(/[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}/g, '<redacted-email>')
        .replace(/\b(?:\d{1,3}\.){3}\d{1,3}\b/g, '<redacted-ip>')
        .replace(/(?:\/Users\/|\/home\/|C:\\Users\\)[^\s"']+/gi, '<redacted-path>')
        .replace(/Bearer\s+[A-Za-z0-9._~+/-]+/gi, 'Bearer <redacted-token>');
    }

    openModal('인앱 빠른 매뉴얼 · 자가 진단 Doctor', `
      <div class="guide-tablist" role="tablist" aria-label="인앱 매뉴얼 및 자가 진단 탭">
        <button type="button" class="guide-tab" id="tabGuideQuick" role="tab" data-guide-tab="quickstart" aria-selected="${activeTab === 'quickstart' ? 'true' : 'false'}" aria-controls="panelGuide_quickstart" tabindex="${activeTab === 'quickstart' ? '0' : '-1'}">① 5분 빠른 시작</button>
        <button type="button" class="guide-tab" id="tabGuideMcp" role="tab" data-guide-tab="mcp" aria-selected="${activeTab === 'mcp' ? 'true' : 'false'}" aria-controls="panelGuide_mcp" tabindex="${activeTab === 'mcp' ? '0' : '-1'}">② MCP·에이전트</button>
        <button type="button" class="guide-tab" id="tabGuideGlossary" role="tab" data-guide-tab="glossary" aria-selected="${activeTab === 'glossary' ? 'true' : 'false'}" aria-controls="panelGuide_glossary" tabindex="${activeTab === 'glossary' ? '0' : '-1'}">③ 핵심 용어</button>
        <button type="button" class="guide-tab" id="tabGuideDoctor" role="tab" data-guide-tab="doctor" aria-selected="${activeTab === 'doctor' ? 'true' : 'false'}" aria-controls="panelGuide_doctor" tabindex="${activeTab === 'doctor' ? '0' : '-1'}">④ 자가 진단</button>
      </div>

      <section class="guide-panel" id="panelGuide_quickstart" role="tabpanel" aria-labelledby="tabGuideQuick" ${activeTab === 'quickstart' ? '' : 'hidden'}>
        <p class="onb-helper">처음이라면 아래 세 걸음만 차례로 따라 해 보세요.</p>
        <div id="guideThreeStepRoot">${renderThreeStepSetupHtml()}</div>
        ${!state.mobInstallDismissed && !isStandaloneDisplay() ? `
          <div class="mob-install-chip" id="guideInstallTip" style="display:flex">
            <span>${f4Icon('phone', 13)} <b>홈 화면에 추가:</b> ${window.__ptInstallPrompt ? '지금 설치해 앱처럼 바로 열 수 있어요.' : '브라우저 메뉴에서 "홈 화면에 추가"를 눌러 보세요.'}</span>
            <div class="mob-install-chip-acts">
              ${window.__ptInstallPrompt ? '<button type="button" class="btn xs primary" id="btnGuideInstallApp">설치</button>' : ''}
              <button type="button" class="btn xs ghost" id="btnGuideInstallDismiss" aria-label="홈 화면 설치 안내 숨기기">닫기</button>
            </div>
          </div>
        ` : ''}
      </section>

      <section class="guide-panel" id="panelGuide_mcp" role="tabpanel" aria-labelledby="tabGuideMcp" ${activeTab === 'mcp' ? '' : 'hidden'}>
        <div style="display:flex;align-items:center;justify-content:space-between;gap:8px;flex-wrap:wrap">
          <p class="onb-helper" style="flex:1">사용 환경에 맞춰 <b>무설치 MCP</b>(가장 빠름) 또는 <b>설치형 리포터</b>(상시 무인·Outbox)를 선택하세요.</p>
          <button type="button" class="btn sm primary" id="btnGuideOpenConnect">${f4Icon('bolt', 13)} 에이전트 연결 열기</button>
        </div>
        <div class="guide-tbl-wrap">
          <table>
            <thead><tr><th>항목</th><th>${f4Icon('bolt', 13)} 무설치 MCP (권장)</th><th>${f4Icon('box', 13)} 설치형 리포터</th></tr></thead>
            <tbody>
              <tr><td><b>설치 필요</b></td><td>없음 (URL + Bearer 토큰 1줄)</td><td>OS별 백그라운드 서비스 설치</td></tr>
              <tr><td><b>지원 대상</b></td><td>Claude Code · Codex · Cursor · Windsurf · Antigravity</td><td>무인 Linux/macOS/Windows 워크스테이션</td></tr>
              <tr><td><b>오프라인 Outbox</b></td><td>에이전트 세션 중 실시간 호출</td><td>단절 시 로컬 큐 보관 후 자동 재전송</td></tr>
              <tr><td><b>Blind E2EE 릴레이</b></td><td>HTTPS /mcp 직접 또는 릴레이 경유</td><td>PEERS_RELAY_* 아웃바운드 터널 기본 지원</td></tr>
            </tbody>
          </table>
        </div>
        <div>
          <div class="f-label" style="margin-bottom:6px">제공 MCP 도구 21종</div>
          <div class="guide-tools-list">
            ${MCP_TOOLS_DOC.map(t => `<div class="guide-tool-item"><code>${esc(t.name)}</code><span>${esc(t.desc)}</span></div>`).join('')}
          </div>
        </div>
      </section>

      <section class="guide-panel" id="panelGuide_glossary" role="tabpanel" aria-labelledby="tabGuideGlossary" ${activeTab === 'glossary' ? '' : 'hidden'}>
        <p class="onb-helper">peers-team이 멀티 에이전트 충돌과 위험 변경을 통제하기 위해 사용하는 핵심 개념 7가지입니다.</p>
        <div class="guide-grid-2">
          ${GLOSSARY_ITEMS.map(g => `
            <div class="guide-card">
              <div class="guide-card-head"><b>${esc(g.term)}</b></div>
              <p>${esc(g.desc)}</p>
            </div>
          `).join('')}
        </div>
      </section>

      <section class="guide-panel" id="panelGuide_doctor" role="tabpanel" aria-labelledby="tabGuideDoctor" ${activeTab === 'doctor' ? '' : 'hidden'}>
        <div class="doc-head-bar">
          <span class="onb-helper">브라우저에서 읽기 전용 신호 7종을 실시간 점검합니다 (DB 쓰기 0건).</span>
          <div style="display:flex;gap:6px;flex-wrap:wrap">
            <button type="button" class="btn xs" id="btnDoctorRecheck">↻ 다시 점검</button>
            <button type="button" class="btn xs primary" id="btnDoctorCopyReport">${f4Icon('clipboard', 13)} 진단 리포트 복사 (개인정보 자동 마스킹)</button>
          </div>
        </div>
        <div class="doc-checks" id="doctorChecksList">${renderDoctorRowsHtml()}</div>
        <div class="f-label" style="margin-top:4px">자주 겪는 증상별 문제 해결 (5종)</div>
        <div class="doc-acc-list">
          ${TROUBLESHOOT_ITEMS.map((item, idx) => `
            <details class="doc-acc">
              <summary>${idx + 1}. ${esc(item.title)}</summary>
              <div class="doc-acc-body">
                <div><b>원인:</b> ${esc(item.cause)}</div>
                <div><b>조치:</b> ${esc(item.fix)}</div>
                <div class="doc-code-row">
                  <code>${esc(item.cmd)}</code>
                  <button type="button" class="btn xs" data-doc-copy="${esc(item.cmd)}" aria-label="${esc(item.title)} 조치 명령 복사">명령 복사</button>
                </div>
              </div>
            </details>
          `).join('')}
        </div>
      </section>
      <span class="sr-only" id="guideLiveRegion" aria-live="polite"></span>
    `, () => { closeModal(true); }, false, null, { wide: true });

    const subBtn = document.getElementById('btnSubmitModal');
    const canBtn = document.getElementById('btnCancelModal');
    if (subBtn) subBtn.hidden = true;
    if (canBtn) canBtn.textContent = '닫기';

    const guideLive = document.getElementById('guideLiveRegion');
    const guideTabBtns = Array.from(document.querySelectorAll('#modalBody [data-guide-tab]'));

    function activateGuideTab(tabKey, moveFocus = false) {
      if (!validTabs.includes(tabKey)) return;
      activeTab = tabKey;
      guideTabBtns.forEach(b => {
        const isSel = b.dataset.guideTab === tabKey;
        b.setAttribute('aria-selected', isSel ? 'true' : 'false');
        b.tabIndex = isSel ? 0 : -1;
        if (isSel && moveFocus) b.focus();
      });
      validTabs.forEach(k => {
        const p = document.getElementById(`panelGuide_${k}`);
        if (p) p.hidden = k !== tabKey;
      });
      if (tabKey === 'doctor') runDoctorRefresh(false);
    }

    async function runDoctorRefresh(force = true) {
      const btn = document.getElementById('btnDoctorRecheck');
      if (btn && force) { btn.disabled = true; btn.textContent = '점검 중...'; }
      try {
        await fetchHealthSnap(force);
        const list = document.getElementById('doctorChecksList');
        if (list && list.isConnected) list.innerHTML = renderDoctorRowsHtml();
        if (force && guideLive) guideLive.textContent = '자가 진단 점검이 완료되었습니다.';
      } finally {
        if (btn && force) { btn.disabled = false; btn.textContent = '↻ 다시 점검'; }
      }
    }

    guideTabBtns.forEach((b, idx) => {
      b.addEventListener('click', () => activateGuideTab(b.dataset.guideTab, false));
      b.addEventListener('keydown', ev => {
        let nextIdx = null;
        if (ev.key === 'ArrowRight') nextIdx = (idx + 1) % guideTabBtns.length;
        else if (ev.key === 'ArrowLeft') nextIdx = (idx - 1 + guideTabBtns.length) % guideTabBtns.length;
        else if (ev.key === 'Home') nextIdx = 0;
        else if (ev.key === 'End') nextIdx = guideTabBtns.length - 1;
        if (nextIdx !== null) {
          ev.preventDefault();
          activateGuideTab(guideTabBtns[nextIdx].dataset.guideTab, true);
        }
      });
    });

    bindThreeStepSetup(document.getElementById('guideThreeStepRoot'), {
      onAction: () => closeModal(true)
    });
    document.getElementById('btnGuideGoProject')?.addEventListener('click', () => { closeModal(true); openProjectModal(null); });
    document.getElementById('btnGuideGoDevice')?.addEventListener('click', () => { closeModal(true); openAddDeviceModal(); });
    document.getElementById('btnGuideOpenConnect')?.addEventListener('click', () => { closeModal(true); openAddDeviceModal(); });
    document.getElementById('btnGuideGoOnb')?.addEventListener('click', () => { closeModal(true); openOnboardingHome(); });
    document.getElementById('btnGuideJumpDoctor')?.addEventListener('click', () => activateGuideTab('doctor', true));
    document.getElementById('btnGuideInstallApp')?.addEventListener('click', async () => {
      const p = window.__ptInstallPrompt;
      if (!p) return;
      try { await p.prompt(); await p.userChoice; } catch {}
      window.__ptInstallPrompt = null;
      document.getElementById('guideInstallTip')?.remove();
      syncMobInstallUi();
    });
    document.getElementById('btnGuideInstallDismiss')?.addEventListener('click', () => {
      state.mobInstallDismissed = true;
      try { localStorage.setItem('pt.mob.installDismissed', '1'); } catch {}
      document.getElementById('guideInstallTip')?.remove();
      syncMobInstallUi();
    });
    document.getElementById('btnDoctorRecheck')?.addEventListener('click', () => runDoctorRefresh(true));
    document.getElementById('btnDoctorCopyReport')?.addEventListener('click', e => {
      copyWithFeedback(buildRedactedDiagnosticReport(), e.currentTarget, guideLive, '개인정보가 마스킹된 진단 리포트가 복사되었습니다.');
    });
    document.querySelectorAll('#modalBody [data-doc-copy]').forEach(btn => {
      btn.addEventListener('click', () => {
        copyWithFeedback(btn.dataset.docCopy || '', btn, guideLive, '조치 명령어가 복사되었습니다.');
      });
    });

    if (activeTab === 'doctor') runDoctorRefresh(false);
  }

  function showTokenModal(hostId, token) {
    const masked = token.length > 10 ? `${token.slice(0, 6)}••••••••${token.slice(-4)}` : '••••••••••••';
    openModal(`1회성 컴퓨터 토큰 (${hostId})`, `
      <div class="muted" style="font-size:11.5px;text-wrap:pretty">이 토큰은 다시 조회할 수 없어요. 지금 복사해 MCP 설정 또는 리포터 환경변수에 저장하세요. 잃어버리면 컴퓨터 상세에서 다시 발급할 수 있어요.</div>
      <div class="term-box" id="tokRevealBox" style="user-select:all;letter-spacing:.3px">${esc(masked)}</div>
      <div style="display:flex;gap:6px;flex-wrap:wrap">
        <button type="button" class="btn sm" id="btnTokReveal" aria-pressed="false">원문 보기</button>
        <button type="button" class="btn sm primary" id="btnTokCopy">토큰 복사</button>
      </div>
    `, () => { closeModal(); }, false, null, { submitBusyLabel: '' });
    const subBtn = document.getElementById('btnSubmitModal');
    if (subBtn) subBtn.textContent = '확인';
    let revealed = false;
    document.getElementById('btnTokReveal')?.addEventListener('click', e => {
      revealed = !revealed;
      const box = document.getElementById('tokRevealBox');
      if (box) box.textContent = revealed ? token : masked;
      e.currentTarget.textContent = revealed ? '숨기기' : '원문 보기';
      e.currentTarget.setAttribute('aria-pressed', revealed ? 'true' : 'false');
    });
    document.getElementById('btnTokCopy')?.addEventListener('click', async e => {
      const btn = e.currentTarget;
      try {
        await navigator.clipboard.writeText(token);
        btn.textContent = '✓ 복사됨';
        toast('컴퓨터 토큰이 복사됐어요.', 'ok');
        setTimeout(() => { btn.textContent = '토큰 복사'; }, 1800);
      } catch { toast('복사 권한이 없어 원문을 직접 선택해 복사하세요.', 'info'); }
    });
  }

  // =========================================================
  // 인증 게이트 & SSE & 초기화
  // =========================================================
  function closeSse() {
    if (state.sseSource) {
      try { state.sseSource.close(); } catch { /* ignore */ }
      state.sseSource = null;
    }
    state.sseConnected = false;
  }

  function updateAuthUi() {
    const pill = document.getElementById('topAuthPill');
    const lbl = document.getElementById('topAuthLabel');
    const logoutBtn = document.getElementById('btnAuthLogout');
    const a = state.auth || {};
    const showPill = a.auth_mode && a.auth_mode !== 'none' && a.authenticated;
    if (pill) pill.hidden = !showPill;
    if (showPill && lbl) {
      const provLabel = a.provider === 'password' ? 'ID/PW'
        : a.provider === 'browser_session' ? '기기 페어링'
        : a.provider === 'dpop' ? 'DPoP'
        : a.provider === 'local_token' ? '로컬'
        : 'CF Access';
      const who = a.user || (a.provider === 'browser_session' ? '페어링 기기' : 'admin');
      lbl.textContent = `${who} · ${provLabel}`;
    }
    if (logoutBtn) {
      logoutBtn.hidden = !(showPill && a.provider === 'password');
    }
    const resetDemoBtn = document.getElementById('btnResetDemo');
    if (resetDemoBtn) {
      const isLocalDemo = (!a.auth_mode || a.auth_mode === 'none') && (location.hostname === '127.0.0.1' || location.hostname === 'localhost');
      resetDemoBtn.hidden = !isLocalDemo;
    }
  }

  function showAuthOverlay(errMsg) {
    const ov = document.getElementById('authOverlay');
    const app = document.getElementById('appRoot');
    const a = state.auth || {};
    const pwSec = document.getElementById('authPasswordSec');
    const cfSec = document.getElementById('authCloudflareSec');
    const divEl = document.getElementById('authDivider');
    const pillEl = document.getElementById('authModePill');
    const errBox = document.getElementById('authErrorBox');

    const pwOn = Boolean(a.password_enabled);
    const cfOn = Boolean(a.cloudflare_enabled);
    if (pwSec) pwSec.hidden = !pwOn;
    if (cfSec) cfSec.hidden = !cfOn;
    if (divEl) divEl.hidden = !(pwOn && cfOn);
    if (pillEl) {
      pillEl.textContent = (pwOn && cfOn)
        ? 'ID/PW · Cloudflare Access'
        : (pwOn ? 'ID / 비밀번호' : (cfOn ? 'Cloudflare Access' : '인증 필요'));
    }
    if (errBox) {
      const pwInp = document.getElementById('authPassword');
      if (errMsg) {
        errBox.textContent = errMsg;
        errBox.hidden = false;
        if (pwInp) { pwInp.setAttribute('aria-invalid', 'true'); pwInp.setAttribute('aria-describedby', 'authErrorBox'); }
      } else {
        errBox.textContent = '';
        errBox.hidden = true;
        if (pwInp) { pwInp.removeAttribute('aria-invalid'); pwInp.removeAttribute('aria-describedby'); }
      }
    }
    if (app) app.classList.add('auth-locked');
    if (ov) ov.hidden = false;
    if (pwOn) {
      const uInp = document.getElementById('authUsername');
      const pInp = document.getElementById('authPassword');
      setTimeout(() => {
        if (uInp && !uInp.value) uInp.focus();
        else if (pInp) pInp.focus();
      }, 30);
    } else {
      const pairInp = document.getElementById('authPairCodeInput');
      if (pairInp) setTimeout(() => pairInp.focus(), 30);
    }
  }

  function hideAuthOverlay() {
    const ov = document.getElementById('authOverlay');
    const app = document.getElementById('appRoot');
    const errBox = document.getElementById('authErrorBox');
    const uInp = document.getElementById('authUsername');
    const pInp = document.getElementById('authPassword');
    if (ov) ov.hidden = true;
    if (app) app.classList.remove('auth-locked');
    if (errBox) {
      errBox.textContent = '';
      errBox.hidden = true;
    }
    if (uInp) { uInp.removeAttribute('aria-invalid'); uInp.removeAttribute('aria-describedby'); }
    if (pInp) { pInp.removeAttribute('aria-invalid'); pInp.removeAttribute('aria-describedby'); }
    showPairError('');
  }

  function handleUnauthorized() {
    closeSse();
    state.auth.authenticated = false;
    state.auth.user = null;
    state.auth.provider = null;
    updateAuthUi();
    showAuthOverlay('세션이 만료되었습니다. 다시 로그인하세요.');
  }

  async function checkAuth() {
    try {
      const res = await fetch(`${API_BASE}/api/auth/me`, { credentials: 'include' });
      const data = await res.json().catch(() => ({}));
      state.auth = {
        authenticated: Boolean(data.authenticated),
        auth_mode: data.auth_mode || 'none',
        password_enabled: Boolean(data.password_enabled),
        cloudflare_enabled: Boolean(data.cloudflare_enabled),
        user: data.user || null,
        provider: data.provider || null,
        person_id: data.person_id || data.member_person_id || null
      };
      if (data.person_id || data.member_person_id) {
        state.currentPersonId = String(data.person_id || data.member_person_id);
      }
    } catch {
      // 서버 오프라인 시 기존 오프라인 배너 흐름으로 폴백
      state.auth = {
        authenticated: true,
        auth_mode: 'none',
        password_enabled: false,
        cloudflare_enabled: false,
        user: null,
        provider: null,
        person_id: null
      };
    }
    return state.auth.auth_mode === 'none' || state.auth.authenticated;
  }

  async function submitPasswordLogin(e) {
    e.preventDefault();
    const uInp = document.getElementById('authUsername');
    const pInp = document.getElementById('authPassword');
    const btn = document.getElementById('btnAuthLogin');
    const errBox = document.getElementById('authErrorBox');
    const username = (uInp?.value || '').trim();
    const password = pInp?.value || '';
    if (!username || !password) return;

    if (errBox) errBox.hidden = true;
    await runWithSubmitGuard(btn, async () => {
      try {
        const res = await fetch(`${API_BASE}/api/auth/login`, {
          method: 'POST',
          credentials: 'include',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({ username, password })
        });
        const data = await res.json().catch(() => ({}));
        if (!res.ok) {
          let msg = data.error || `로그인 실패 (HTTP ${res.status})`;
          if (res.status === 401) msg = '아이디 또는 비밀번호가 올바르지 않습니다.';
          else if (res.status === 429) msg = '로그인 시도가 너무 많습니다. 잠시 후 다시 시도하세요.';
          if (errBox) {
            errBox.textContent = msg;
            errBox.hidden = false;
          }
          if (pInp) { pInp.setAttribute('aria-invalid', 'true'); pInp.setAttribute('aria-describedby', 'authErrorBox'); }
          return;
        }
        if (pInp) { pInp.value = ''; pInp.removeAttribute('aria-invalid'); pInp.removeAttribute('aria-describedby'); }
        if (uInp) { uInp.removeAttribute('aria-invalid'); uInp.removeAttribute('aria-describedby'); }
        await checkAuth();
        if (state.auth.authenticated || state.auth.auth_mode === 'none') {
          hideAuthOverlay();
          updateAuthUi();
          await refreshAll();
          connectSse();
          await applyPendingEnroll();
        }
      } catch (err) {
        if (errBox) {
          errBox.textContent = `서버 연결 오류: ${err.message}`;
          errBox.hidden = false;
        }
      }
    }, { busyLabel: '로그인 중…' });
  }

  async function recheckCloudflareAuth() {
    const btn = document.getElementById('btnCfRecheck');
    if (btn) { btn.disabled = true; btn.textContent = '인증 확인 중...'; }
    try {
      const ok = await checkAuth();
      if (ok) {
        hideAuthOverlay();
        updateAuthUi();
        await refreshAll();
        connectSse();
        await applyPendingEnroll();
      } else if (location.protocol !== 'file:') {
        location.reload();
      } else {
        toast('Cloudflare Access 인증이 아직 확인되지 않았습니다.', 'err');
      }
    } finally {
      if (btn) { btn.disabled = false; btn.textContent = 'Cloudflare Access 인증 다시 확인'; }
    }
  }

  async function logoutAuth() {
    if (!confirm('로그아웃할까요?\n다시 들어오려면 대표의 새 링크가 필요해요')) return;
    try {
      await fetch(`${API_BASE}/api/auth/logout`, {
        method: 'POST',
        credentials: 'include',
        headers: { 'Content-Type': 'application/json' },
        body: '{}'
      });
    } catch { /* ignore */ }
    closeSse();
    state.auth.authenticated = false;
    state.auth.user = null;
    state.auth.provider = null;
    updateAuthUi();
    showAuthOverlay();
    toast('로그아웃되었습니다.', 'ok');
  }

  function connectSse() {
    closeSse();
    try {
      const es = new EventSource(`${API_BASE}/api/team/stream`, { withCredentials: true });
      state.sseSource = es;
      es.onopen = () => {
        state.sseConnected = true;
        state._sseErrCount = 0;
        updateTopChrome();
      };
      es.onerror = () => {
        state.sseConnected = false;
        state._sseErrCount = (state._sseErrCount || 0) + 1;
        updateTopChrome();
        if (navigator.onLine === false || state._sseErrCount >= 2) {
          setApiOffline(navigator.onLine === false ? '네트워크 연결 없음' : '실시간 SSE 재연결 대기');
        }
      };
      // BB-07: 구조화 질문 카드/일괄 지시/에이전트 깨우기 이벤트는 활성 스레드 detail 캐시를
      // 무효화해 interactions를 즉시 재수집한 뒤 전체 갱신 (다른 이유 이벤트는 기존대로 refreshAll).
      const onSseFrame = async ev => {
        let msg = null;
        try {
          msg = JSON.parse(ev.data || '{}');
          state.feedEvents.unshift({ at: Date.now(), kind: msg.reason || msg.event || 'stream', msg: JSON.stringify(msg.data || msg) });
          if (state.feedEvents.length > 30) state.feedEvents.pop();
        } catch { /* ignore */ }
        const reason = String((msg && (msg.reason || msg.event)) || '');
        if (['interaction_created', 'interaction_answered', 'interaction_dismissed', 'threads_bulk_reply', 'agent_wake'].includes(reason) && state.activeThreadId) {
          try { await ensureThreadDetail(state.activeThreadId, true); } catch { /* ignore */ }
        }
        if (userHoldsUi() || (typeof hasUnsavedReplyDraft === 'function' && hasUnsavedReplyDraft())) {
          state.pendingSseRefresh = true;
          return;
        }
        await refreshAll();
      };
      es.onmessage = onSseFrame;
      try { es.addEventListener('update', onSseFrame); } catch { /* older browsers */ }
    } catch { /* ignore */ }
  }

  async function formatCodeFingerprint(code, urlStr) {
    const raw = `${code}|${urlStr}`;
    try {
      if (crypto && crypto.subtle) {
        const buf = await crypto.subtle.digest('SHA-256', new TextEncoder().encode(raw));
        const hex = Array.from(new Uint8Array(buf)).slice(0, 8).map(b => b.toString(16).padStart(2, '0')).join('').toUpperCase();
        return `지문(SHA-256): ${hex.match(/.{1,4}/g).join(' ')}`;
      }
    } catch { /* fallback below */ }
    let h = 2166136261;
    for (let i = 0; i < raw.length; i++) { h ^= raw.charCodeAt(i); h = Math.imul(h, 16777619); }
    const hex = (h >>> 0).toString(16).padStart(8, '0').toUpperCase();
    return `지문: ${hex.slice(0, 4)} ${hex.slice(4, 8)}`;
  }

  function rfc3986Encode(str) {
    return encodeURIComponent(String(str)).replace(/[!'()*]/g, c =>
      '%' + c.charCodeAt(0).toString(16).toUpperCase()
    );
  }

  function sanitizeEnrollUrl(rawUrl) {
    const defaultOrigin = (API_BASE || location.origin || '').replace(/\/$/, '');
    const trimmed = (rawUrl || '').trim();
    const candidate = trimmed || defaultOrigin;
    if (!candidate || /['"`\\\s<>|;&$()]/.test(candidate)) return null;
    try {
      const parsed = new URL(candidate);
      if (parsed.protocol !== 'http:' && parsed.protocol !== 'https:') return null;
      if (parsed.username || parsed.password) return null;
      const isSameOrigin = defaultOrigin && parsed.origin === defaultOrigin;
      const isLoopback = ['127.0.0.1', 'localhost', '[::1]'].includes(parsed.hostname);
      if (!isSameOrigin && !isLoopback) return null;
      return parsed.origin;
    } catch {
      return null;
    }
  }

  // =========================================================
  // BB-04: 순수 Vanilla JS QR 코드 (ISO/IEC 18004 · Byte 모드 · ECC-L · Version 1..8)
  // 외부 CDN/라이브러리 없음. 결과는 흰 여백(quiet zone) + 짙은 모듈 SVG 문자열.
  // =========================================================
  const QR_ECC_PER_BLOCK = [7, 10, 15, 20, 26, 18, 20, 24];
  const QR_NUM_BLOCKS = [1, 1, 1, 1, 1, 2, 2, 2];

  function qrRawModules(v) {
    let r = (16 * v + 128) * v + 64;
    if (v >= 2) {
      const na = Math.floor(v / 7) + 2;
      r -= (25 * na - 10) * na - 55;
      if (v >= 7) r -= 36;
    }
    return r;
  }

  function qrGfMul(x, y) {
    let z = 0;
    for (let i = 7; i >= 0; i--) {
      z = (z << 1) ^ ((z >>> 7) * 0x11D);
      z ^= ((y >>> i) & 1) * x;
    }
    return z & 0xFF;
  }

  function qrRsDivisor(deg) {
    const r = new Array(deg).fill(0);
    r[deg - 1] = 1;
    let root = 1;
    for (let i = 0; i < deg; i++) {
      for (let j = 0; j < deg; j++) {
        r[j] = qrGfMul(r[j], root);
        if (j + 1 < deg) r[j] ^= r[j + 1];
      }
      root = qrGfMul(root, 2);
    }
    return r;
  }

  function qrRsRemainder(data, div) {
    const res = new Array(div.length).fill(0);
    for (const b of data) {
      const f = b ^ res.shift();
      res.push(0);
      div.forEach((c, i) => { res[i] ^= qrGfMul(c, f); });
    }
    return res;
  }

  function qrAlignPositions(v) {
    if (v === 1) return [];
    const n = Math.floor(v / 7) + 2;
    const size = v * 4 + 17;
    const step = Math.ceil((v * 4 + 4) / (n * 2 - 2)) * 2;
    const r = [6];
    for (let pos = size - 7; r.length < n; pos -= step) r.splice(1, 0, pos);
    return r;
  }

  function qrPenalty(m, size) {
    let score = 0;
    let dark = 0;
    for (let dir = 0; dir < 2; dir++) {
      for (let a = 0; a < size; a++) {
        const line = [];
        let run = 0;
        let prev = null;
        for (let b = 0; b < size; b++) {
          const c = dir ? m[b][a] : m[a][b];
          line.push(c);
          if (c === prev) { run++; if (run === 5) score += 3; else if (run > 5) score++; } else { prev = c; run = 1; }
        }
        for (let i = 0; i + 6 < size; i++) {
          if (line[i] && !line[i + 1] && line[i + 2] && line[i + 3] && line[i + 4] && !line[i + 5] && line[i + 6]) {
            const before = i >= 4 && !line[i - 1] && !line[i - 2] && !line[i - 3] && !line[i - 4];
            const after = i + 10 < size && !line[i + 7] && !line[i + 8] && !line[i + 9] && !line[i + 10];
            if (before || after) score += 40;
          }
        }
      }
    }
    for (let y = 0; y < size; y++) {
      for (let x = 0; x < size; x++) {
        if (m[y][x]) dark++;
        if (x + 1 < size && y + 1 < size && m[y][x] === m[y][x + 1] && m[y][x] === m[y + 1][x] && m[y][x] === m[y + 1][x + 1]) score += 3;
      }
    }
    const total = size * size;
    score += (Math.ceil(Math.abs(dark * 20 - total * 10) / total) - 1) * 10;
    return score;
  }

  function buildQrMatrix(text, forceMask) {
    const bytes = Array.from(new TextEncoder().encode(String(text)));
    let ver = 0;
    let dataCap = 0;
    for (let v = 1; v <= 8; v++) {
      const cap = Math.floor(qrRawModules(v) / 8) - QR_ECC_PER_BLOCK[v - 1] * QR_NUM_BLOCKS[v - 1];
      if (12 + bytes.length * 8 <= cap * 8) { ver = v; dataCap = cap; break; }
    }
    if (!ver) return null;
    const size = ver * 4 + 17;

    // 1. 비트스트림 (Byte 모드 0100 + 8비트 길이 + 데이터 + 종결자 + 패딩)
    const bits = [];
    const put = (val, len) => { for (let i = len - 1; i >= 0; i--) bits.push((val >>> i) & 1); };
    put(4, 4);
    put(bytes.length, 8);
    bytes.forEach(b => put(b, 8));
    put(0, Math.min(4, dataCap * 8 - bits.length));
    while (bits.length % 8) bits.push(0);
    const data = [];
    for (let i = 0; i < bits.length; i += 8) {
      let b = 0;
      for (let j = 0; j < 8; j++) b = (b << 1) | bits[i + j];
      data.push(b);
    }
    for (let pad = 0xEC; data.length < dataCap; pad ^= 0xEC ^ 0x11) data.push(pad);

    // 2. Reed-Solomon (GF(256)) 블록 분할 + 인터리브
    const numBlocks = QR_NUM_BLOCKS[ver - 1];
    const eccLen = QR_ECC_PER_BLOCK[ver - 1];
    const rawCw = Math.floor(qrRawModules(ver) / 8);
    const numShort = numBlocks - (rawCw % numBlocks);
    const shortLen = Math.floor(rawCw / numBlocks);
    const div = qrRsDivisor(eccLen);
    const blocks = [];
    for (let i = 0, k = 0; i < numBlocks; i++) {
      const dat = data.slice(k, k + shortLen - eccLen + (i < numShort ? 0 : 1));
      k += dat.length;
      const ecc = qrRsRemainder(dat, div);
      if (i < numShort) dat.push(0);
      blocks.push(dat.concat(ecc));
    }
    const codewords = [];
    for (let i = 0; i < blocks[0].length; i++) {
      blocks.forEach((blk, j) => {
        if (i !== shortLen - eccLen || j >= numShort) codewords.push(blk[i]);
      });
    }

    // 3. 매트릭스: 기능 패턴(파인더·타이밍·정렬·포맷·버전)
    const modules = Array.from({ length: size }, () => new Array(size).fill(false));
    const isFn = Array.from({ length: size }, () => new Array(size).fill(false));
    const setFn = (x, y, dark) => { modules[y][x] = dark; isFn[y][x] = true; };
    for (let i = 0; i < size; i++) { setFn(6, i, i % 2 === 0); setFn(i, 6, i % 2 === 0); }
    const finder = (cx, cy) => {
      for (let dy = -4; dy <= 4; dy++) {
        for (let dx = -4; dx <= 4; dx++) {
          const d = Math.max(Math.abs(dx), Math.abs(dy));
          const xx = cx + dx;
          const yy = cy + dy;
          if (xx >= 0 && xx < size && yy >= 0 && yy < size) setFn(xx, yy, d !== 2 && d !== 4);
        }
      }
    };
    finder(3, 3); finder(size - 4, 3); finder(3, size - 4);
    const ap = qrAlignPositions(ver);
    ap.forEach((ax, i) => {
      ap.forEach((ay, j) => {
        if ((i === 0 && j === 0) || (i === 0 && j === ap.length - 1) || (i === ap.length - 1 && j === 0)) return;
        for (let dy = -2; dy <= 2; dy++) {
          for (let dx = -2; dx <= 2; dx++) setFn(ax + dx, ay + dy, Math.max(Math.abs(dx), Math.abs(dy)) !== 1);
        }
      });
    });
    const drawFormat = mask => {
      const d = (1 << 3) | mask; // ECC-L = 01
      let rem = d;
      for (let i = 0; i < 10; i++) rem = (rem << 1) ^ ((rem >>> 9) * 0x537);
      const fb = ((d << 10) | rem) ^ 0x5412;
      const bit = i => ((fb >>> i) & 1) !== 0;
      for (let i = 0; i <= 5; i++) setFn(8, i, bit(i));
      setFn(8, 7, bit(6)); setFn(8, 8, bit(7)); setFn(7, 8, bit(8));
      for (let i = 9; i < 15; i++) setFn(14 - i, 8, bit(i));
      for (let i = 0; i < 8; i++) setFn(size - 1 - i, 8, bit(i));
      for (let i = 8; i < 15; i++) setFn(8, size - 15 + i, bit(i));
      setFn(8, size - 8, true);
    };
    drawFormat(0);
    if (ver >= 7) {
      let rem = ver;
      for (let i = 0; i < 12; i++) rem = (rem << 1) ^ ((rem >>> 11) * 0x1F25);
      const vb = (ver << 12) | rem;
      for (let i = 0; i < 18; i++) {
        const c = ((vb >>> i) & 1) !== 0;
        const a = size - 11 + (i % 3);
        const b = Math.floor(i / 3);
        setFn(a, b, c); setFn(b, a, c);
      }
    }

    // 4. 코드워드 배치 (지그재그)
    let bi = 0;
    for (let right = size - 1; right >= 1; right -= 2) {
      if (right === 6) right = 5;
      for (let vert = 0; vert < size; vert++) {
        for (let j = 0; j < 2; j++) {
          const x = right - j;
          const y = ((right + 1) & 2) === 0 ? size - 1 - vert : vert;
          if (!isFn[y][x] && bi < codewords.length * 8) {
            modules[y][x] = ((codewords[bi >>> 3] >>> (7 - (bi & 7))) & 1) !== 0;
            bi++;
          }
        }
      }
    }

    // 5. 마스크 선택(최소 페널티) 및 포맷 비트 확정
    const applyMask = mask => {
      for (let y = 0; y < size; y++) {
        for (let x = 0; x < size; x++) {
          let inv;
          switch (mask) {
            case 0: inv = (x + y) % 2 === 0; break;
            case 1: inv = y % 2 === 0; break;
            case 2: inv = x % 3 === 0; break;
            case 3: inv = (x + y) % 3 === 0; break;
            case 4: inv = (Math.floor(x / 3) + Math.floor(y / 2)) % 2 === 0; break;
            case 5: inv = ((x * y) % 2) + ((x * y) % 3) === 0; break;
            case 6: inv = (((x * y) % 2) + ((x * y) % 3)) % 2 === 0; break;
            default: inv = (((x + y) % 2) + ((x * y) % 3)) % 2 === 0; break;
          }
          if (!isFn[y][x] && inv) modules[y][x] = !modules[y][x];
        }
      }
    };
    let best = 0;
    if (typeof forceMask === 'number') {
      best = forceMask;
    } else {
      let bestPen = Infinity;
      for (let m = 0; m < 8; m++) {
        applyMask(m); drawFormat(m);
        const p = qrPenalty(modules, size);
        if (p < bestPen) { bestPen = p; best = m; }
        applyMask(m); // XOR 이므로 다시 적용하면 원복
      }
    }
    applyMask(best);
    drawFormat(best);
    return { size, version: ver, mask: best, modules };
  }

  function renderQrCodeSvg(text, opts) {
    const o = opts || {};
    const qr = buildQrMatrix(text);
    if (!qr) return '';
    const border = Number.isInteger(o.border) ? o.border : 4;
    const n = qr.size + border * 2;
    let d = '';
    for (let y = 0; y < qr.size; y++) {
      for (let x = 0; x < qr.size; x++) {
        if (qr.modules[y][x]) d += `M${x + border} ${y + border}h1v1h-1z`;
      }
    }
    const label = esc(o.label || 'QR 코드');
    return `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 ${n} ${n}" role="img" aria-label="${label}" shape-rendering="crispEdges" preserveAspectRatio="xMidYMid meet"><rect width="${n}" height="${n}" fill="#ffffff"/><path d="${d}" fill="#0f172a"/></svg>`;
  }

  // =========================================================
  // BB-04: 기기 로그인 · 1회용 페어링 (QR) · 로그인 기기 관리
  // - /api/access/* 는 #pair= 처리, 모달 열기, 로그인 폼 제출 시에만 지연 호출한다 (구버전 teamd 404 방지).
  // =========================================================
  state.pendingPairCode = null;
  state.access = { creds: [], requireSignIn: null, supported: null, pair: null, timer: null, busy: false };

  function normalizePairCode(v) {
    const c = String(v || '').toUpperCase().replace(/[^A-Z0-9]/g, '').slice(0, 8);
    return c.length > 4 ? `${c.slice(0, 4)}-${c.slice(4)}` : c;
  }

  function detectBrowserDeviceLabel() {
    const ua = String(navigator.userAgent || '');
    const os = /iPhone|iPad|iPod/.test(ua) ? 'iOS'
      : /Android/.test(ua) ? 'Android'
      : /Windows/.test(ua) ? 'Windows'
      : /Mac OS X|Macintosh/.test(ua) ? 'macOS'
      : /Linux|X11/.test(ua) ? 'Linux' : '기기';
    const br = /Edg\//.test(ua) ? 'Edge'
      : /OPR\/|Opera/.test(ua) ? 'Opera'
      : /Firefox\//.test(ua) ? 'Firefox'
      : /Chrome\/|CriOS\//.test(ua) ? 'Chrome'
      : /Safari\//.test(ua) ? 'Safari' : '브라우저';
    return `${br} · ${os}`;
  }

  // location.hash 의 #pair=XXXX-XXXX 를 네트워크 호출 전에 즉시 제거(히스토리/Referer 유출 방지)
  function consumePairFragment() {
    const hash = location.hash || '';
    if (!/^#pair=/i.test(hash)) return null;
    try { history.replaceState(null, '', location.pathname + location.search); } catch { /* ignore */ }
    const raw = hash.slice('#pair='.length);
    if (!/^[A-Za-z0-9-]{4,16}$/.test(raw)) return null;
    const code = normalizePairCode(raw);
    return /^[A-Z0-9]{4}-[A-Z0-9]{4}$/.test(code) ? code : null;
  }

  async function accessCall(method, url, body, extraHeaders) {
    try {
      const res = await fetch(`${API_BASE}${url}`, {
        method,
        credentials: 'include',
        headers: { 'Content-Type': 'application/json', ...(extraHeaders || {}) },
        body: body === undefined ? undefined : JSON.stringify(body)
      });
      const text = await res.text();
      let data = {};
      try { data = text ? JSON.parse(text) : {}; } catch { data = {}; }
      return { ok: res.ok, status: res.status, data: data && typeof data === 'object' ? data : {} };
    } catch {
      return { ok: false, status: 0, data: {} };
    }
  }

  function accessErrorMessage(r, fallback) {
    if (r.status === 0) return '서버에 연결할 수 없습니다. 네트워크를 확인하세요.';
    if (r.status === 404) return '이 teamd 버전은 기기 로그인(페어링) API를 아직 지원하지 않습니다.';
    if (r.status === 429) return '시도가 너무 많습니다. 잠시 후 다시 시도하세요.';
    if (r.status === 401 || r.status === 400 || r.status === 410) return '코드가 올바르지 않거나 만료되었습니다. 새 코드를 발급받으세요.';
    if (r.data && r.data.code === 'machine_access_management_forbidden') return '머신 토큰으로는 접근 설정을 변경할 수 없습니다. 브라우저에서 로그인한 뒤 시도하세요.';
    return (r.data && r.data.error) || fallback || `요청 실패 (HTTP ${r.status})`;
  }

  async function accessExchange(code, label) {
    return accessCall('POST', '/api/access/exchange', {
      code: normalizePairCode(code),
      label: String(label || '').trim() || detectBrowserDeviceLabel(),
      mode: 'browser'
    });
  }

  function showPairError(msg, code) {
    const box = document.getElementById('authPairError');
    const inp = document.getElementById('authPairCodeInput');
    if (box) { box.textContent = msg || ''; box.hidden = !msg; }
    if (inp) {
      if (msg) { inp.setAttribute('aria-invalid', 'true'); inp.setAttribute('aria-describedby', 'authPairError'); }
      else { inp.removeAttribute('aria-invalid'); inp.removeAttribute('aria-describedby'); }
      if (code) inp.value = code;
    }
  }

  async function submitAuthPairForm(e) {
    if (e) e.preventDefault();
    const inp = document.getElementById('authPairCodeInput');
    const lab = document.getElementById('authPairLabelInput');
    const btn = document.getElementById('btnAuthPairSubmit');
    const code = normalizePairCode(inp ? inp.value : '');
    if (!/^[A-Z0-9]{4}-[A-Z0-9]{4}$/.test(code)) {
      showPairError('XXXX-XXXX 형식의 8자리 코드를 입력하세요.');
      if (inp) inp.focus();
      return;
    }
    showPairError('');
    await runWithSubmitGuard(btn, async () => {
      const r = await accessExchange(code, lab ? lab.value : '');
      if (!r.ok) {
        showPairError(accessErrorMessage(r, '페어링 로그인에 실패했습니다.'));
        return;
      }
      if (inp) inp.value = '';
      await checkAuth();
      if (state.auth.authenticated || state.auth.auth_mode === 'none') {
        hideAuthOverlay();
        updateAuthUi();
        toast('기기가 안전하게 로그인되었습니다.', 'ok');
        await refreshAll();
        connectSse();
      } else {
        showPairError('로그인 세션을 확인하지 못했습니다. 다시 시도하세요.');
      }
    }, { busyLabel: '확인 중…' });
  }

  // 부팅 시 #pair= 코드가 있을 때만 교환 호출 (없으면 /api/access/* 는 절대 호출하지 않음)
  async function exchangePendingPairCode() {
    const code = state.pendingPairCode;
    if (!code) return null;
    const r = await accessExchange(code, detectBrowserDeviceLabel());
    if (r.ok) state.pendingPairCode = null;
    return { ok: r.ok, code, message: r.ok ? '' : accessErrorMessage(r, '페어링 코드를 확인하지 못했습니다.') };
  }

  function accTimeMs(v) {
    if (v === null || v === undefined || v === '') return 0;
    if (typeof v === 'number') return v < 1e12 ? v * 1000 : v;
    const n = Number(v);
    if (Number.isFinite(n) && String(v).trim() !== '') return n < 1e12 ? n * 1000 : n;
    const t = Date.parse(String(v));
    return Number.isNaN(t) ? 0 : t;
  }

  function accKindMeta(kind) {
    const k = String(kind || '').toLowerCase();
    if (k.includes('dpop')) return ['indigo', 'DPoP CLI'];
    if (k.includes('browser') || k.includes('session')) return ['cyan', '브라우저 세션'];
    if (k.includes('local') || k.includes('token') || k.includes('machine')) return ['neutral', '로컬 토큰'];
    return ['neutral', kind ? String(kind) : '기타'];
  }

  function formatMmSs(sec) {
    const s = Math.max(0, Math.floor(sec));
    return `${String(Math.floor(s / 60)).padStart(2, '0')}:${String(s % 60).padStart(2, '0')}`;
  }

  function stopAccessCountdown() {
    if (state.access.timer) { clearInterval(state.access.timer); state.access.timer = null; }
  }

  function accessLive(msg) {
    const el = document.getElementById('accLive');
    if (el) el.textContent = msg;
  }

  function tickAccessCountdown() {
    const p = state.access.pair;
    const el = document.getElementById('accCountdown');
    if (!p || !el) { stopAccessCountdown(); return; }
    const left = Math.max(0, Math.ceil((p.expiresMs - Date.now()) / 1000));
    if (left <= 0) {
      stopAccessCountdown();
      el.textContent = '만료됨 · 새 코드를 발급하세요';
      el.classList.add('expired');
      const qr = document.getElementById('accQrFrame');
      if (qr) qr.classList.add('expired');
      accessLive('1회용 코드가 만료되었습니다.');
      return;
    }
    el.textContent = `남은 시간 ${formatMmSs(left)}`;
  }

  function renderAccessPair() {
    const wrap = document.getElementById('accPairResult');
    const p = state.access.pair;
    if (!wrap) return;
    if (!p) { wrap.hidden = true; wrap.innerHTML = ''; return; }
    const ttlMin = Number(p.ttlMin) > 0 ? Number(p.ttlMin) : 5;
    const svg = renderQrCodeSvg(p.url, { label: `기기 로그인 페어링 QR 코드 (${p.code})` });
    wrap.innerHTML = `
      <div class="acc-qr-box">
        <div class="acc-qr-frame" id="accQrFrame">${svg || '<p class="acc-note" style="padding:12px">QR 코드를 만들 수 없습니다. 아래 코드를 직접 입력하세요.</p>'}</div>
        <div class="acc-code" id="accPairCode" aria-label="1회용 페어링 코드">${esc(p.code)}</div>
        <div class="acc-countdown" id="accCountdown" role="timer" aria-live="off"></div>
        <div class="acc-row acc-row-center">
          <button type="button" class="acc-btn" id="btnCopyPairCode">코드 복사</button>
          <button type="button" class="acc-btn" id="btnCopyPairLink">페어링 링크 복사</button>
        </div>
        <p class="acc-note">다른 기기 카메라로 QR을 스캔하거나, 로그인 화면의 “1회용 페어링 코드”에 입력하세요. <strong>${ttlMin}분 유효 · 1회용</strong>입니다.</p>
      </div>`;
    wrap.hidden = false;
    document.getElementById('btnCopyPairCode')?.addEventListener('click', e => copyWithFeedback(p.code, e.currentTarget, document.getElementById('accLive'), '페어링 코드가 복사되었습니다.'));
    document.getElementById('btnCopyPairLink')?.addEventListener('click', e => copyWithFeedback(p.url, e.currentTarget, document.getElementById('accLive'), '페어링 링크가 복사되었습니다.'));
    stopAccessCountdown();
    tickAccessCountdown();
    state.access.timer = setInterval(tickAccessCountdown, 1000);
  }

  async function issuePairCode() {
    const btn = document.getElementById('btnIssuePairCode');
    const lab = document.getElementById('accPairLabelInput');
    const err = document.getElementById('accPairError');
    if (err) { err.hidden = true; err.textContent = ''; }
    const pairKey = (btn && btn.dataset && btn.dataset.idemKey) || currentModalIdempotencyKey();
    if (btn && btn.dataset) btn.dataset.idemKey = pairKey;
    await runWithSubmitGuard(btn, async () => {
      const label = lab ? lab.value.trim() : '';
      const r = await accessCall('POST', '/api/access/pair', label ? { label } : {}, idempotencyHeaders(pairKey));
      if (!r.ok || !r.data.code) {
        const msg = accessErrorMessage(r, '페어링 코드를 발급하지 못했습니다.');
        if (err) { err.textContent = msg; err.hidden = false; }
        accessLive(msg);
        return;
      }
      if (btn && btn.dataset) btn.dataset.idemKey = makeIdempotencyKey();
      const ttl = Number(r.data.ttl_sec) > 0 ? Number(r.data.ttl_sec) : 300;
      const ttlMin = Math.max(1, Math.round(ttl / 60));
      const expMs = accTimeMs(r.data.expires_at) || (Date.now() + ttl * 1000);
      const code = normalizePairCode(r.data.code);
      const frag = typeof r.data.pair_fragment === 'string' && /^#pair=[A-Za-z0-9-]{4,16}$/i.test(r.data.pair_fragment) ? r.data.pair_fragment : `#pair=${code}`;
      state.access.pair = {
        code,
        ttlMin,
        expiresMs: expMs,
        url: `${location.origin === 'null' ? '' : location.origin}${location.pathname}${frag}`
      };
      renderAccessPair();
      accessLive(`1회용 QR과 코드가 발급되었습니다. ${ttlMin}분 안에 사용하세요.`);
    }, { busyLabel: '발급하는 중…' });
  }

  function renderAccessCreds() {
    const list = document.getElementById('accessCredsList');
    const banner = document.getElementById('accCredsBanner');
    const chk = document.getElementById('chkAccessRequireSignIn');
    const lbl = document.getElementById('accRequireLabel');
    const a = state.access;
    if (banner) {
      banner.hidden = a.supported !== false;
      banner.textContent = a.supported === false ? '이 teamd 버전은 기기 로그인 관리 API를 아직 지원하지 않습니다. teamd를 업데이트하면 이 화면에서 로그인된 기기를 확인하고 폐기할 수 있습니다.' : '';
    }
    if (chk) {
      chk.disabled = a.supported !== true || a.busy;
      chk.checked = a.requireSignIn === true;
    }
    if (lbl) lbl.textContent = a.supported === false ? '로그인 필수: 사용할 수 없음' : (a.requireSignIn === null ? '로그인 필수: 확인 중…' : `로그인 필수: ${a.requireSignIn ? '켜짐' : '꺼짐'}`);
    if (!list) return;
    if (a.supported !== true) { list.innerHTML = ''; return; }
    if (!a.creds.length) {
      list.innerHTML = '<p class="acc-note">로그인된 기기가 없습니다. 위에서 1회용 QR · 코드를 발급해 기기를 추가하세요.</p>';
      return;
    }
    list.innerHTML = a.creds.map(c => {
      const [kcls, klabel] = accKindMeta(c.kind);
      const last = accTimeMs(c.last_used_at);
      const created = accTimeMs(c.created_at);
      const exp = accTimeMs(c.expires_at);
      const revoked = Boolean(c.revoked_at);
      const meta = [
        last ? `마지막 사용 ${fmtTimeAgo(last)}` : (created ? `생성 ${fmtTimeAgo(created)}` : ''),
        exp && !revoked ? `만료 ${new Date(exp).toLocaleDateString('ko-KR')}` : ''
      ].filter(Boolean).join(' · ');
      const name = c.label || c.cred_id || '이름 없는 기기';
      return `
        <div class="acc-cred" role="listitem" data-cred-id="${esc(c.cred_id)}">
          <div class="acc-cred-top">
            <span class="acc-cred-label">${esc(name)}</span>
            ${revoked || !c.cred_id ? '' : `<button type="button" class="acc-btn danger" data-revoke-cred="${esc(c.cred_id)}" data-revoke-current="${c.current ? '1' : '0'}" aria-label="${esc(name)} 기기 폐기">폐기</button>`}
          </div>
          <div class="acc-badges">
            <span class="acc-badge ${kcls}">${esc(klabel)}</span>
            ${c.current ? '<span class="acc-badge ok">현재 기기</span>' : ''}
            ${c.device_bound ? '<span class="acc-badge violet">DPoP 키 결속</span>' : ''}
            ${revoked ? '<span class="acc-badge danger">폐기됨</span>' : ''}
          </div>
          ${meta ? `<div class="acc-cred-meta">${esc(meta)}</div>` : ''}
        </div>`;
    }).join('');
    list.querySelectorAll('[data-revoke-cred]').forEach(b => b.addEventListener('click', () => revokeAccessCred(b.dataset.revokeCred, b.dataset.revokeCurrent === '1')));
  }

  async function loadAccessCreds() {
    const r = await accessCall('GET', '/api/access/credentials');
    if (!document.getElementById('accessCredsList')) return;
    if (r.status === 404 || r.status === 405) {
      state.access.supported = false;
      state.access.creds = [];
    } else if (r.ok) {
      state.access.supported = true;
      state.access.creds = Array.isArray(r.data.credentials) ? r.data.credentials : [];
      state.access.requireSignIn = typeof r.data.require_sign_in === 'boolean' ? r.data.require_sign_in : state.access.requireSignIn;
    } else {
      state.access.supported = r.status === 0 ? null : true;
      const list = document.getElementById('accessCredsList');
      if (list) list.innerHTML = `<div class="auth-error" role="alert">${esc(accessErrorMessage(r, '기기 목록을 불러오지 못했습니다.'))}</div>`;
      renderAccessCredsChrome();
      return;
    }
    renderAccessCreds();
  }

  function renderAccessCredsChrome() {
    const chk = document.getElementById('chkAccessRequireSignIn');
    const lbl = document.getElementById('accRequireLabel');
    if (chk) chk.disabled = state.access.supported !== true;
    if (lbl && state.access.supported !== true) lbl.textContent = '로그인 필수: 확인할 수 없음';
  }

  async function revokeAccessCred(id, isCurrent) {
    if (!id) return;
    const msg = isCurrent
      ? '현재 사용 중인 이 기기를 폐기하면 즉시 로그아웃됩니다. 계속하시겠습니까?'
      : '이 기기의 로그인을 폐기하시겠습니까? 해당 기기는 다시 로그인해야 합니다.';
    if (!confirm(msg)) return;
    const r = await accessCall('DELETE', `/api/access/credentials/${encodeURIComponent(id)}`);
    if (!r.ok) {
      toast(accessErrorMessage(r, '기기 폐기에 실패했습니다.'), 'err');
      return;
    }
    toast('기기 로그인을 폐기했습니다.', 'ok');
    accessLive('기기 로그인을 폐기했습니다.');
    await loadAccessCreds();
    if (isCurrent) { await checkAuth(); updateAuthUi(); if (state.auth.auth_mode !== 'none' && !state.auth.authenticated) { closeModal(true); handleUnauthorized(); } }
  }

  // 자기 잠금 방지: 현재 브라우저를 먼저 페어링 로그인(pair → exchange)한다
  async function signInThisDevice() {
    const pr = await accessCall('POST', '/api/access/pair', { label: detectBrowserDeviceLabel() });
    if (!pr.ok || !pr.data.code) return { ok: false, message: accessErrorMessage(pr, '현재 기기 로그인용 코드를 발급하지 못했습니다.') };
    const ex = await accessExchange(pr.data.code, detectBrowserDeviceLabel());
    if (!ex.ok) return { ok: false, message: accessErrorMessage(ex, '현재 기기 로그인에 실패했습니다.') };
    return { ok: true };
  }

  async function setRequireSignIn(enabled) {
    const a = state.access;
    const note = document.getElementById('accRequireNote');
    const chk = document.getElementById('chkAccessRequireSignIn');
    const say = (m, isErr) => {
      if (note) { note.textContent = m; note.classList.toggle('err', Boolean(isErr)); }
      accessLive(m);
    };
    a.busy = true;
    if (chk) chk.disabled = true;
    try {
      let r = await accessCall('PUT', '/api/access/require-sign-in', { enabled });
      let selfSigned = false;
      if (enabled && r.status === 409 && r.data && r.data.code === 'sign_in_this_device_first') {
        say('현재 기기를 먼저 로그인하는 중입니다…');
        const login = await signInThisDevice();
        if (!login.ok) { say(login.message, true); toast(login.message, 'err'); return; }
        selfSigned = true;
        r = await accessCall('PUT', '/api/access/require-sign-in', { enabled: true });
      }
      if (!r.ok) {
        const m = accessErrorMessage(r, '로그인 필수 설정을 변경하지 못했습니다.');
        say(m, true);
        toast(m, 'err');
        return;
      }
      a.requireSignIn = typeof r.data.require_sign_in === 'boolean' ? r.data.require_sign_in : enabled;
      say(selfSigned ? '현재 기기 로그인 후 인증 강제를 활성화했습니다.' : (a.requireSignIn ? '로그인 필수를 켰습니다.' : '로그인 필수를 껐습니다.'));
      toast(selfSigned ? '현재 기기 로그인 후 인증 강제를 활성화했습니다.' : (a.requireSignIn ? '로그인 필수를 켰습니다.' : '로그인 필수를 껐습니다.'), 'ok');
      if (selfSigned) { await checkAuth(); updateAuthUi(); }
    } finally {
      a.busy = false;
      await loadAccessCreds();
      const chk2 = document.getElementById('chkAccessRequireSignIn');
      if (chk2) chk2.checked = a.requireSignIn === true;
    }
  }

  function openDeviceAccessModal() {
    stopAccessCountdown();
    state.access.pair = null;
    state.access.supported = null;
    state.access.requireSignIn = null;
    state.access.creds = [];
    openModal('기기 로그인 · 페어링', `
      <section class="acc-sec" aria-labelledby="accGuardTitle">
        <h4 id="accGuardTitle">로그인 필수 (Require Sign-In)</h4>
        <label class="acc-switch" for="chkAccessRequireSignIn">
          <input type="checkbox" id="chkAccessRequireSignIn" disabled>
          <span id="accRequireLabel">로그인 필수: 확인 중…</span>
        </label>
        <p class="acc-note" id="accRequireNote" role="status">켜면 로그인하지 않은 기기는 콘솔에 접근할 수 없습니다. 이 기기가 아직 로그인되어 있지 않으면 자동으로 먼저 로그인한 뒤 적용되어 스스로 잠기지 않습니다.</p>
      </section>
      <section class="acc-sec" aria-labelledby="accPairTitle">
        <h4 id="accPairTitle">다른 기기에서 열기 (QR · 1회용 페어링 코드)</h4>
        <div class="auth-field">
          <label for="accPairLabelInput">기기 이름 (선택)</label>
          <input id="accPairLabelInput" type="text" maxlength="40" placeholder="예: 내 휴대폰" autocomplete="off" autocapitalize="off" spellcheck="false">
        </div>
        <button type="button" class="acc-btn primary" id="btnIssuePairCode"><span aria-hidden="true">${f4Icon('phone', 14)}</span> 1회용 QR · 코드 발급 (5분)</button>
        <div class="auth-error" id="accPairError" role="alert" hidden></div>
        <div id="accPairResult" hidden></div>
      </section>
      <section class="acc-sec" aria-labelledby="accCredsTitle">
        <h4 id="accCredsTitle">로그인된 기기</h4>
        <div class="acc-banner" id="accCredsBanner" role="status" hidden></div>
        <div id="accessCredsList" role="list"><p class="acc-note">불러오는 중…</p></div>
      </section>
      <span class="sr-only" id="accLive" aria-live="polite"></span>
    `, () => { issuePairCode(); }, false, null, { wide: true });
    state._modalCleanup = () => { stopAccessCountdown(); state.access.pair = null; };
    const submitBtn = document.getElementById('btnSubmitModal');
    const cancelBtn = document.getElementById('btnCancelModal');
    if (submitBtn) submitBtn.hidden = true;
    if (cancelBtn) cancelBtn.textContent = '닫기';
    document.getElementById('btnIssuePairCode')?.addEventListener('click', issuePairCode);
    document.getElementById('chkAccessRequireSignIn')?.addEventListener('change', e => setRequireSignIn(Boolean(e.target.checked)));
    loadAccessCreds();
  }

  function consumeEnrollFragment() {
    const hash = location.hash || '';
    if (!hash.startsWith('#enroll=')) return null;
    const encoded = hash.slice('#enroll='.length);
    try { history.replaceState(null, '', location.pathname + location.search); } catch { /* ignore */ }
    try {
      const sp = new URLSearchParams(decodeURIComponent(encoded));
      const code = (sp.get('c') || '').trim();
      const os = (sp.get('os') || 'macos').trim().toLowerCase();
      const url = sanitizeEnrollUrl(sp.get('u') || '');
      if (!/^enr_[A-Za-z0-9_-]{4,128}$/.test(code)) return null;
      if (!['macos', 'linux', 'windows'].includes(os)) return null;
      if (!url) return null;
      return { code, os, url };
    } catch {
      return null;
    }
  }

  async function applyPendingEnroll() {
    const pe = state.pendingEnroll;
    if (!pe) return;
    state.pendingEnroll = null;
    openAddDeviceModal();
    document.getElementById('tabOnbInstaller')?.click();
    const targetOsBtn = document.querySelector(`#onbOsSeg .os-seg-btn[data-os="${pe.os}"]`);
    if (targetOsBtn) {
      targetOsBtn.click();
    } else {
      document.querySelectorAll('#onbOsSeg .os-seg-btn').forEach(b => {
        const active = b.dataset.os === pe.os;
        b.classList.toggle('active', active);
        b.setAttribute('aria-pressed', active ? 'true' : 'false');
      });
    }
    const urlInp = document.getElementById('onbTeamdUrl');
    if (urlInp) urlInp.value = pe.url;
    const baseOrigin = (API_BASE || location.origin || '').replace(/\/$/, '');
    const instUrl = `${baseOrigin}/api/devices/installer?os=${rfc3986Encode(pe.os)}&code=${rfc3986Encode(pe.code)}&teamd_url=${rfc3986Encode(pe.url)}`;
    const dl = document.getElementById('onbDownloadLink');
    if (dl) dl.href = instUrl;
    const cl = document.getElementById('onbCodeLabel');
    if (cl) cl.textContent = `코드: ${pe.code}`;
    const ol = document.getElementById('onbOneLiner');
    if (ol && /^https?:\/\/[A-Za-z0-9:\/?&=._~%\[\]-]+$/.test(instUrl)) {
      ol.textContent = pe.os === 'windows'
        ? `powershell -ExecutionPolicy Bypass -Command "irm '${instUrl}' | iex"`
        : `curl -fsSL '${instUrl}' | bash`;
    }
    const fragParams = new URLSearchParams({ os: pe.os, c: pe.code, u: pe.url });
    const fragEl = document.getElementById('onbFragLink');
    if (fragEl) fragEl.textContent = `${location.origin}${location.pathname}#enroll=${encodeURIComponent(fragParams.toString())}`;
    const fpEl = document.getElementById('onbFingerprint');
    if (fpEl) fpEl.textContent = await formatCodeFingerprint(pe.code, pe.url);
    const rb = document.getElementById('onbResultBox');
    if (rb) rb.hidden = false;
    const eb = document.getElementById('mobEnrollBanner');
    if (eb) {
      eb.hidden = false;
      const sub = document.getElementById('mobEnrollBannerSub');
      if (sub) sub.textContent = `OS: ${pe.os} · 대상: ${pe.url} (URL #fragment 즉시 제거 완료)`;
    }
    toast('#fragment 연결 코드를 불러왔습니다 (URL에서 즉시 제거됨).', 'ok');
  }

  let _lastWakeTick = Date.now();
  let _wakeProbeInFlight = false;
  async function handleWakeReconnect(reason) {
    if (_wakeProbeInFlight || !state.auth.authenticated) return;
    _wakeProbeInFlight = true;
    try {
      await fetch(`${API_BASE}/health`, { cache: 'no-store' });
      if (!state.sseConnected || reason === 'clock-jump') {
        connectSse();
      }
      if (userHoldsUi() || (typeof hasUnsavedReplyDraft === 'function' && hasUnsavedReplyDraft())) {
        state.pendingSseRefresh = true;
      } else {
        await refreshAll();
      }
    } catch {
      closeSse();
      setTimeout(() => { if (state.auth.authenticated) connectSse(); }, 1200);
    } finally {
      _wakeProbeInFlight = false;
    }
  }

  const PRESENCE_REFRESH_INTERVAL_MS = 60_000;
  let _presenceRefreshTimer = null;

  function stopPresenceRefreshTimer() {
    if (_presenceRefreshTimer !== null) {
      clearInterval(_presenceRefreshTimer);
      _presenceRefreshTimer = null;
    }
  }

  function startPresenceRefreshTimer() {
    stopPresenceRefreshTimer();
    _presenceRefreshTimer = setInterval(() => {
      if (document.visibilityState !== 'visible') return;
      if (!state.auth || !state.auth.authenticated) return;
      if ((typeof userHoldsUi === 'function' && userHoldsUi()) ||
          (typeof hasUnsavedReplyDraft === 'function' && hasUnsavedReplyDraft())) {
        state.pendingSseRefresh = true;
        return;
      }
      if (typeof refreshAll === 'function') refreshAll();
    }, PRESENCE_REFRESH_INTERVAL_MS);
  }

  function startWakeWatch() {
    if (startWakeWatch._started) {
      startPresenceRefreshTimer();
      return;
    }
    startWakeWatch._started = true;
    document.addEventListener('visibilitychange', () => {
      if (document.visibilityState === 'visible') handleWakeReconnect('visible');
    });
    window.addEventListener('pageshow', e => {
      if (e && e.persisted) {
        closeSse();
        handleWakeReconnect('pageshow-bfcache');
      } else {
        handleWakeReconnect('pageshow');
      }
    });
    window.addEventListener('pagehide', stopPresenceRefreshTimer);
    window.addEventListener('beforeunload', stopPresenceRefreshTimer);
    window.addEventListener('online', () => {
      const ob = document.getElementById('offlineBanner');
      if (ob) ob.hidden = true;
      handleWakeReconnect('online');
    });
    window.addEventListener('offline', () => {
      closeSse();
      setApiOffline('네트워크 연결이 끊어졌습니다');
    });
    setInterval(() => {
      const now = Date.now();
      const delta = now - _lastWakeTick;
      _lastWakeTick = now;
      if (delta > 10_000 || delta < -10_000) {
        handleWakeReconnect('clock-jump');
      }
    }, 2000);
    startPresenceRefreshTimer();
  }

  document.addEventListener('focusout', () => setTimeout(flushPendingSseRefresh, 60));
  document.addEventListener('selectionchange', () => setTimeout(flushPendingSseRefresh, 60));
