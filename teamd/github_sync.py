"""GitHub REST API branch synchronization, drift detection, and area violation checks.

Uses only the Python 3 standard library (no external packages, no ``gh`` CLI,
no local git clone required).
"""

from __future__ import annotations

import json
import sqlite3
import threading
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path, PurePosixPath
from typing import Any, Callable

from teamd import db

FAILING_CHECK_CONCLUSIONS = frozenset(
    {"failure", "timed_out", "cancelled", "action_required", "stale"}
)
PASSING_CHECK_CONCLUSIONS = frozenset({"success", "neutral", "skipped"})
DRIFT_CONFLICT_STATES = frozenset({"dirty", "conflicting"})

AREA_VIOLATION_TITLE_PREFIX = "[area-violation]"
DRIFT_WARN_TITLE_PREFIX = "[drift]"

LIST_PAGE_SIZE = 100
MAX_LIST_PAGES = 30


class GitHubAPIError(RuntimeError):
    """Raised when a GitHub REST API request fails."""

    def __init__(
        self,
        status_code: int,
        url: str,
        message: str,
        body: Any = None,
    ) -> None:
        super().__init__(f"GitHub API error {status_code} for {url}: {message}")
        self.status_code = status_code
        self.url = url
        self.message = message
        self.body = body


def _normalize_posix_path(value: str) -> str:
    p = (value or "").strip().replace("\\", "/")
    while p.startswith("./"):
        p = p[2:]
    p = p.lstrip("/")
    while "//" in p:
        p = p.replace("//", "/")
    return p


def match_scope_glob(path_str: str, pattern: str) -> bool:
    """Match a repository-relative POSIX path against an area scope glob.

    Follows the same rules as ``docs/ci-blueprint.md`` §3:
    - Patterns ending with ``/**`` match the directory prefix and all descendants.
    - All other patterns use ``PurePosixPath.match``.
    """
    norm_path = _normalize_posix_path(path_str)
    norm_pattern = _normalize_posix_path(pattern)
    if not norm_path or not norm_pattern:
        return False

    if norm_pattern in ("**", "**/*"):
        return True

    if norm_pattern.endswith("/**"):
        prefix = norm_pattern[:-3].rstrip("/")
        if not prefix:
            return True
        return norm_path == prefix or norm_path.startswith(prefix + "/")

    return PurePosixPath(norm_path).match(norm_pattern)


def find_area_violations(
    changed_files: list[str], scope_globs: list[str]
) -> list[str]:
    """Return changed file paths that fall outside all declared ``scope_globs``."""
    globs = [g for g in (scope_globs or []) if isinstance(g, str) and g.strip()]
    violations: list[str] = []
    for raw_path in changed_files or []:
        if not isinstance(raw_path, str):
            continue
        path_str = raw_path.strip()
        if not path_str:
            continue
        if not globs or not any(match_scope_glob(path_str, g) for g in globs):
            violations.append(path_str)
    return violations


def summarize_check_runs(payload: dict[str, Any] | list[dict[str, Any]] | None) -> str:
    """Summarize GitHub check-runs payload into passing | failing | pending | unknown."""
    if isinstance(payload, dict):
        runs = payload.get("check_runs") or []
    elif isinstance(payload, list):
        runs = payload
    else:
        runs = []

    if not runs:
        return "unknown"

    has_pending = False
    has_unknown = False
    for run in runs:
        if not isinstance(run, dict):
            continue
        status = str(run.get("status") or "").lower()
        conclusion = str(run.get("conclusion") or "").lower()

        if conclusion in FAILING_CHECK_CONCLUSIONS:
            return "failing"
        if status != "completed" or not conclusion:
            has_pending = True
        elif conclusion not in PASSING_CHECK_CONCLUSIONS:
            has_unknown = True

    if has_pending:
        return "pending"
    if has_unknown:
        return "unknown"
    return "passing"


class GitHubClient:
    """Minimal GitHub REST API client built exclusively on ``urllib.request``."""

    def __init__(
        self,
        token: str = "",
        base_url: str = "https://api.github.com",
        timeout: float = 10.0,
        transport: Callable[..., Any] | None = None,
    ) -> None:
        self.token = token or ""
        self.base_url = (base_url or "https://api.github.com").rstrip("/")
        self.timeout = float(timeout)
        self.transport = transport

    def _headers(self) -> dict[str, str]:
        headers = {
            "Accept": "application/vnd.github+json",
            "User-Agent": "peers-team-teamd",
            "X-GitHub-Api-Version": "2022-11-28",
        }
        if self.token:
            headers["Authorization"] = f"Bearer {self.token}"
        return headers

    def _request_json(
        self,
        method: str,
        path: str,
        params: dict[str, str] | None = None,
    ) -> Any:
        url = f"{self.base_url}{path}"
        if params:
            query = urllib.parse.urlencode(params)
            url = f"{url}?{query}"

        headers = self._headers()

        if self.transport is not None:
            resp = self.transport(method, url, headers, self.timeout)
            if (
                isinstance(resp, tuple)
                and len(resp) == 2
                and isinstance(resp[0], int)
            ):
                status_code, payload = resp
                if isinstance(payload, (bytes, bytearray)):
                    payload = payload.decode("utf-8", errors="replace")
                if isinstance(payload, str):
                    try:
                        payload = json.loads(payload) if payload.strip() else None
                    except ValueError:
                        pass
                if status_code >= 400:
                    msg = (
                        payload.get("message", str(payload))
                        if isinstance(payload, dict)
                        else str(payload)
                    )
                    raise GitHubAPIError(status_code, url, msg, body=payload)
                return payload
            if isinstance(resp, (bytes, bytearray)):
                text = resp.decode("utf-8", errors="replace")
                return json.loads(text) if text.strip() else None
            if isinstance(resp, str):
                return json.loads(resp) if resp.strip() else None
            return resp

        req = urllib.request.Request(url, method=method, headers=headers)
        try:
            with urllib.request.urlopen(req, timeout=self.timeout) as resp:
                raw = resp.read()
                if not raw:
                    return None
                return json.loads(raw.decode("utf-8"))
        except urllib.error.HTTPError as exc:
            raw_err = b""
            try:
                raw_err = exc.read()
            except Exception:
                pass
            finally:
                try:
                    exc.close()
                except Exception:
                    pass
            parsed_err: Any = raw_err.decode("utf-8", errors="replace") if raw_err else ""
            msg = str(exc.reason)
            if isinstance(parsed_err, str) and parsed_err.strip():
                try:
                    parsed_err = json.loads(parsed_err)
                    if isinstance(parsed_err, dict) and parsed_err.get("message"):
                        msg = str(parsed_err["message"])
                except ValueError:
                    msg = parsed_err.strip()
            raise GitHubAPIError(exc.code, url, msg, body=parsed_err) from exc
        except urllib.error.URLError as exc:
            raise GitHubAPIError(0, url, str(exc.reason)) from exc

    def get_branch(self, repo: str, branch: str) -> dict[str, Any] | None:
        """GET /repos/{repo}/branches/{branch}. Returns None on HTTP 404."""
        encoded_branch = urllib.parse.quote(branch, safe="/")
        try:
            data = self._request_json("GET", f"/repos/{repo}/branches/{encoded_branch}")
        except GitHubAPIError as exc:
            if exc.status_code == 404:
                return None
            raise
        return data if isinstance(data, dict) else None

    def compare(self, repo: str, base: str, head: str) -> dict[str, Any]:
        """GET /repos/{repo}/compare/{base}...{head}."""
        enc_base = urllib.parse.quote(base, safe="/")
        enc_head = urllib.parse.quote(head, safe="/")
        data = self._request_json("GET", f"/repos/{repo}/compare/{enc_base}...{enc_head}")
        return data if isinstance(data, dict) else {}

    def list_pulls(
        self,
        repo: str,
        head_branch: str | None = None,
        state: str = "all",
    ) -> list[dict[str, Any]]:
        """GET /repos/{repo}/pulls."""
        params: dict[str, str] = {"state": state}
        if head_branch:
            if ":" in head_branch:
                params["head"] = head_branch
            else:
                owner = repo.split("/", 1)[0]
                params["head"] = f"{owner}:{head_branch}"
        data = self._request_json("GET", f"/repos/{repo}/pulls", params=params)
        return data if isinstance(data, list) else []

    def get_pull(self, repo: str, pr_number: int) -> dict[str, Any]:
        """GET /repos/{repo}/pulls/{pr_number}."""
        data = self._request_json("GET", f"/repos/{repo}/pulls/{int(pr_number)}")
        return data if isinstance(data, dict) else {}

    def list_pull_files(self, repo: str, pr_number: int) -> list[dict[str, Any]]:
        """GET /repos/{repo}/pulls/{pr_number}/files."""
        return self._get_all_pages(f"/repos/{repo}/pulls/{int(pr_number)}/files")

    def _get_all_pages(self, path: str, list_key: str | None = None) -> list[dict[str, Any]]:
        """Collect a paginated list; ``list_key`` names the array in an object response.

        Stops at the first short page, or at ``MAX_LIST_PAGES`` (GitHub itself lists at
        most 3,000 files per pull request).
        """
        items: list[dict[str, Any]] = []
        for page in range(1, MAX_LIST_PAGES + 1):
            data = self._request_json(
                "GET", path, params={"per_page": str(LIST_PAGE_SIZE), "page": str(page)}
            )
            if list_key is not None and isinstance(data, dict):
                data = data.get(list_key)
            batch = data if isinstance(data, list) else []
            items.extend(batch)
            if len(batch) < LIST_PAGE_SIZE:
                break
        return items

    def list_check_runs(self, repo: str, ref: str) -> str:
        """GET /repos/{repo}/commits/{ref}/check-runs -> passing|failing|pending|unknown."""
        enc_ref = urllib.parse.quote(ref, safe="")
        try:
            runs = self._get_all_pages(
                f"/repos/{repo}/commits/{enc_ref}/check-runs", "check_runs"
            )
        except GitHubAPIError as exc:
            if exc.status_code == 404:
                return "unknown"
            raise
        return summarize_check_runs(runs)


def _select_area_pr(
    pulls: list[dict[str, Any]], branch: str
) -> dict[str, Any] | None:
    """Pick the most relevant PR for an area branch (open first, else latest merged)."""
    matching: list[dict[str, Any]] = []
    for pr in pulls:
        if not isinstance(pr, dict):
            continue
        head = pr.get("head")
        if isinstance(head, dict) and head.get("ref") and head.get("ref") != branch:
            continue
        matching.append(pr)

    open_prs = [p for p in matching if str(p.get("state") or "").lower() == "open"]
    if open_prs:
        open_prs.sort(key=lambda p: int(p.get("number") or 0), reverse=True)
        return open_prs[0]

    merged_prs = [
        p
        for p in matching
        if bool(p.get("merged")) or bool(p.get("merged_at")) or bool(p.get("merge_commit_sha"))
    ]
    if merged_prs:
        merged_prs.sort(key=lambda p: int(p.get("number") or 0), reverse=True)
        return merged_prs[0]

    return None


def _ensure_auto_thread(
    conn: sqlite3.Connection,
    *,
    project_id: str,
    area_id: str,
    related_areas: list[str],
    kind: str,
    severity: str,
    title_prefix: str,
    title: str,
    body: str,
    evidence_ref: str | None,
    ts: int,
) -> str | None:
    """Create an automated thread if no active thread with the same prefix exists."""
    existing = conn.execute(
        """
        SELECT thread_id FROM threads
        WHERE project_id = ?
          AND area_id = ?
          AND kind = ?
          AND status IN ('open', 'needs_human')
          AND title LIKE ?
        LIMIT 1
        """,
        (project_id, area_id, kind, f"{title_prefix}%"),
    ).fetchone()
    if existing is not None:
        return None

    thread_id = db.new_id("THR-")
    conn.execute(
        """
        INSERT INTO threads (
            thread_id, project_id, area_id, related_areas, milestone_id,
            task_id, kind, severity, status, title, created_by,
            created_at, updated_at
        ) VALUES (?, ?, ?, ?, NULL, NULL, ?, ?, 'needs_human', ?, 'teamd', ?, ?)
        """,
        (
            thread_id,
            project_id,
            area_id,
            json.dumps(related_areas, ensure_ascii=False),
            kind,
            severity,
            title,
            ts,
            ts,
        ),
    )
    if body:
        conn.execute(
            """
            INSERT INTO thread_comments (
                comment_id, thread_id, author, body, mentions, evidence_ref, created_at
            ) VALUES (?, ?, 'teamd', ?, '[]', ?, ?)
            """,
            (db.new_id("CMT-"), thread_id, body, evidence_ref, ts),
        )
    return thread_id


def sync_project_branches(
    conn: sqlite3.Connection,
    project_id: str,
    client: GitHubClient,
    now: int | None = None,
) -> dict[str, Any]:
    """Synchronize all area branches of a project against the GitHub REST API.

    Returns ``{project_id, synced_areas, drift_warnings, violations, merged_tasks, errors}``.
    """
    ts = int(now) if now is not None else db.now_ms()

    proj = conn.execute(
        "SELECT project_id, repo, default_branch, drift_warn_n FROM projects WHERE project_id = ?",
        (project_id,),
    ).fetchone()
    if proj is None:
        raise LookupError(f"Project not found: {project_id}")

    repo = proj["repo"]
    default_branch = proj["default_branch"] or "main"
    drift_warn_n = int(proj["drift_warn_n"])

    areas = conn.execute(
        "SELECT * FROM areas WHERE project_id = ? ORDER BY created_at ASC",
        (project_id,),
    ).fetchall()

    shared_area_id: str | None = None
    for a in areas:
        if a["name"] == "shared":
            shared_area_id = a["area_id"]
            break

    result: dict[str, Any] = {
        "project_id": project_id,
        "synced_areas": 0,
        "drift_warnings": 0,
        "violations": 0,
        "merged_tasks": 0,
        "errors": [],
    }

    for area in areas:
        area_id = area["area_id"]
        area_name = area["name"]
        branch = area["branch"]
        scope_globs = db._parse_json(area["scope_globs"], [])

        try:
            # 1. Check branch existence
            try:
                branch_info = client.get_branch(repo, branch)
            except GitHubAPIError as exc:
                if exc.status_code == 404:
                    branch_info = None
                else:
                    raise

            if branch_info is None:
                with db.transaction(conn):
                    conn.execute(
                        """
                        UPDATE areas
                        SET branch_state = 'provisioned',
                            last_synced_at = ?
                        WHERE area_id = ?
                        """,
                        (ts, area_id),
                    )
                result["synced_areas"] += 1
                continue

            head_sha = (
                (branch_info.get("commit") or {}).get("sha")
                if isinstance(branch_info.get("commit"), dict)
                else None
            ) or area["head_sha"]

            # 2. Compare against default branch
            cmp_data = client.compare(repo, default_branch, branch)
            ahead_by = int(cmp_data.get("ahead_by") or 0)
            behind_by = int(cmp_data.get("behind_by") or 0)

            # 3. Inspect PRs for this branch
            pulls = client.list_pulls(repo, head_branch=branch, state="all")
            selected_pr = _select_area_pr(pulls, branch)

            pr_detail: dict[str, Any] | None = None
            open_pr_number: int | None = None
            mergeable_state: str | None = None
            ci_status: str | None = None
            pr_merged = False
            merge_commit_sha: str | None = None
            pr_number: int | None = None

            if selected_pr is not None and selected_pr.get("number") is not None:
                pr_number = int(selected_pr["number"])
                pr_detail = client.get_pull(repo, pr_number)
                pr_state = str(
                    pr_detail.get("state") or selected_pr.get("state") or ""
                ).lower()
                pr_head = pr_detail.get("head")
                if isinstance(pr_head, dict) and pr_head.get("sha"):
                    head_sha = str(pr_head["sha"])

                raw_ms = pr_detail.get("mergeable_state")
                mergeable_state = str(raw_ms).lower() if raw_ms else "unknown"
                pr_merged = bool(pr_detail.get("merged"))
                raw_merge_sha = pr_detail.get("merge_commit_sha")
                merge_commit_sha = str(raw_merge_sha) if raw_merge_sha else None

                if pr_state == "open" and not pr_merged:
                    open_pr_number = pr_number

            # 4. Check CI runs for open PR (or head SHA when PR is open)
            if open_pr_number is not None and head_sha:
                ci_status = client.list_check_runs(repo, head_sha)

            # 5. Area scope violation check on open PR
            violation_files: list[str] = []
            area_violation = 0
            if open_pr_number is not None:
                pr_files = client.list_pull_files(repo, open_pr_number)
                changed_files = [
                    f["filename"] if isinstance(f, dict) else str(f)
                    for f in pr_files
                    if (isinstance(f, dict) and f.get("filename"))
                    or isinstance(f, str)
                ]
                violation_files = find_area_violations(changed_files, scope_globs)
                if violation_files:
                    area_violation = 1

            # 6. Determine branch_state
            is_merged = pr_merged and bool(merge_commit_sha) and open_pr_number is None
            is_drift = (
                not is_merged
                and (
                    behind_by >= drift_warn_n
                    or (mergeable_state in DRIFT_CONFLICT_STATES)
                )
            )

            if is_merged:
                branch_state = "merged"
            elif is_drift:
                branch_state = "drift_warn"
            elif (
                open_pr_number is not None
                and ci_status == "passing"
                and mergeable_state == "clean"
                and area_violation == 0
            ):
                branch_state = "ready"
            elif ahead_by > 0 or open_pr_number is not None:
                branch_state = "active"
            else:
                branch_state = "provisioned"

            # 7. Persist updates, auto-threads, and merged task transitions atomically
            merged_count_for_area = 0
            with db.transaction(conn):
                conn.execute(
                    """
                    UPDATE areas
                    SET branch_state = ?,
                        head_sha = ?,
                        ahead_by = ?,
                        behind_by = ?,
                        open_pr_number = ?,
                        ci_status = ?,
                        mergeable_state = ?,
                        area_violation = ?,
                        last_synced_at = ?
                    WHERE area_id = ?
                    """,
                    (
                        branch_state,
                        head_sha,
                        ahead_by,
                        behind_by,
                        open_pr_number,
                        ci_status,
                        mergeable_state,
                        area_violation,
                        ts,
                        area_id,
                    ),
                )

                if area_violation == 1:
                    related = [area_id]
                    if shared_area_id and shared_area_id != area_id:
                        related.append(shared_area_id)
                    files_bullet = "\n".join(f"- {f}" for f in violation_files)
                    _ensure_auto_thread(
                        conn,
                        project_id=project_id,
                        area_id=area_id,
                        related_areas=related,
                        kind="blocker",
                        severity="critical",
                        title_prefix=AREA_VIOLATION_TITLE_PREFIX,
                        title=f"{AREA_VIOLATION_TITLE_PREFIX} {area_name} ({branch}) scope 밖 파일 변경",
                        body=(
                            f"PR #{open_pr_number}에서 영역 '{area_name}'의 허용 scope({', '.join(scope_globs)}) "
                            f"밖 파일 {len(violation_files)}건이 변경되었습니다:\n{files_bullet}"
                        ),
                        evidence_ref=f"pr:{open_pr_number}",
                        ts=ts,
                    )

                if is_drift:
                    reasons: list[str] = []
                    if behind_by >= drift_warn_n:
                        reasons.append(
                            f"behind_by={behind_by} >= drift_warn_n={drift_warn_n}"
                        )
                    if mergeable_state in DRIFT_CONFLICT_STATES:
                        reasons.append(f"mergeable_state={mergeable_state}")
                    _ensure_auto_thread(
                        conn,
                        project_id=project_id,
                        area_id=area_id,
                        related_areas=[area_id],
                        kind="risk",
                        severity="warn",
                        title_prefix=DRIFT_WARN_TITLE_PREFIX,
                        title=f"{DRIFT_WARN_TITLE_PREFIX} {area_name} ({branch}) 드리프트/충돌 경고",
                        body=(
                            f"브랜치 `{branch}`가 `{default_branch}` 대비 동기화가 필요합니다 "
                            f"({', '.join(reasons)}, ahead_by={ahead_by}, behind_by={behind_by})."
                        ),
                        evidence_ref=(
                            f"pr:{open_pr_number}"
                            if open_pr_number is not None
                            else f"compare:{default_branch}...{branch}"
                        ),
                        ts=ts,
                    )

                if is_merged and pr_number is not None and merge_commit_sha:
                    verified_tasks = conn.execute(
                        """
                        SELECT task_id FROM tasks
                        WHERE project_id = ?
                          AND pr_number = ?
                          AND status = 'verified'
                        """,
                        (project_id, pr_number),
                    ).fetchall()
                    for vt in verified_tasks:
                        tid = vt["task_id"]
                        conn.execute(
                            """
                            UPDATE tasks
                            SET status = 'done',
                                merge_sha = ?,
                                last_progress_at = ?,
                                version = version + 1,
                                updated_at = ?
                            WHERE task_id = ?
                            """,
                            (merge_commit_sha, ts, ts, tid),
                        )
                        ev_row = conn.execute(
                            """
                            SELECT target_head FROM evidence
                            WHERE task_id = ? AND valid = 1 AND decision = 'pass'
                              AND target_head IS NOT NULL AND TRIM(target_head) != ''
                            ORDER BY received_at DESC LIMIT 1
                            """,
                            (tid,),
                        ).fetchone()
                        verified_head = str(ev_row["target_head"]) if ev_row else ""
                        if verified_head and not (
                            verified_head.lower().startswith(str(merge_commit_sha).lower()[:7])
                            or str(merge_commit_sha).lower().startswith(verified_head.lower()[:7])
                        ):
                            conn.execute(
                                """
                                INSERT INTO task_comments (comment_id, task_id, author, body, mentions, evidence_ref, created_at, entry_kind)
                                VALUES (?, ?, 'teamd', ?, '[]', NULL, ?, 'comment')
                                """,
                                (
                                    db.new_id("CMT-"),
                                    tid,
                                    f"경고: 검증한 코드({verified_head[:7]})와 병합된 코드({str(merge_commit_sha)[:7]})가 다릅니다. 완료로 처리했지만 변경된 커밋을 확인해 주세요.",
                                    ts,
                                ),
                            )
                        conn.execute(
                            """
                            INSERT INTO task_audit (task_id, at, actor, event, detail)
                            VALUES (?, ?, 'teamd', 'merged', ?)
                            """,
                            (
                                tid,
                                ts,
                                json.dumps(
                                    {
                                        "from": "verified",
                                        "to": "done",
                                        "pr_number": pr_number,
                                        "merge_sha": merge_commit_sha,
                                        "branch": branch,
                                        "area_id": area_id,
                                    },
                                    ensure_ascii=False,
                                ),
                            ),
                        )
                        merged_count_for_area += 1

            result["synced_areas"] += 1
            if area_violation == 1:
                result["violations"] += 1
            if is_drift:
                result["drift_warnings"] += 1
            result["merged_tasks"] += merged_count_for_area

        except Exception as exc:
            result["errors"].append(
                {
                    "area_id": area_id,
                    "branch": branch,
                    "error": str(exc),
                }
            )

    return result


class GitHubSyncLoop:
    """Background periodic GitHub branch sync thread."""

    def __init__(
        self,
        db_path: str | Path,
        client_factory: Callable[[], GitHubClient],
        interval_sec: float = 300.0,
        on_sync: Callable[[dict[str, Any]], None] | None = None,
    ) -> None:
        self.db_path = db_path
        self.client_factory = client_factory
        self.interval_sec = float(interval_sec)
        self.on_sync = on_sync
        self._stop_event = threading.Event()
        self._thread: threading.Thread | None = None
        self._lock = threading.Lock()

    def start(self) -> None:
        with self._lock:
            if self._thread is not None and self._thread.is_alive():
                return
            self._stop_event.clear()
            self._thread = threading.Thread(
                target=self._run_loop,
                name="teamd-github-sync",
                daemon=True,
            )
            self._thread.start()

    def stop(self, timeout: float = 5.0) -> None:
        with self._lock:
            self._stop_event.set()
            thread = self._thread
        if thread is not None and thread.is_alive():
            thread.join(timeout=timeout)

    def sync_now(self, project_id: str | None = None) -> dict[str, Any] | list[dict[str, Any]]:
        conn = db.connect(self.db_path)
        try:
            client = self.client_factory()
            if project_id is not None:
                res = sync_project_branches(conn, project_id, client)
                if self.on_sync is not None:
                    self.on_sync(res)
                return res

            projects = db.list_projects(conn)
            results: list[dict[str, Any]] = []
            for proj in projects:
                res = sync_project_branches(conn, proj["project_id"], client)
                if self.on_sync is not None:
                    self.on_sync(res)
                results.append(res)
            return results
        finally:
            conn.close()

    def _run_loop(self) -> None:
        while not self._stop_event.is_set():
            try:
                self.sync_now()
            except Exception:
                pass
            if self._stop_event.wait(self.interval_sec):
                break
