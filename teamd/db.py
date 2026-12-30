"""SQLite schema, transactions, and live aggregation queries for teamd."""

from __future__ import annotations

import hashlib
import json
import os
import re
import sqlite3
import time
from contextlib import contextmanager
from pathlib import Path
from typing import Any, Iterator

CROCKFORD_BASE32 = "0123456789ABCDEFGHJKMNPQRSTVWXYZ"

ACTIVE_TASK_STATUSES = ("dispatched", "accepted", "running", "verifying")
VALID_TASK_STATUSES = frozenset(
    {
        "queued",
        "dispatched",
        "accepted",
        "running",
        "verifying",
        "verified",
        "done",
        "blocked",
        "requeued",
        "cancelled",
        "human_closed",
    }
)
CLOSED_TASK_STATUSES = frozenset({"done", "cancelled", "human_closed"})
DONE_PROGRESS_STATUSES = frozenset({"done", "human_closed"})
VALID_MILESTONE_STATUSES = frozenset({"planned", "active", "at_risk", "done", "cancelled"})
HEALTH_AT_RISK_BLOCKED_DAYS = 7
HEALTH_AT_RISK_LOW_PROGRESS_DAYS = 3
HEALTH_AT_RISK_REMAINING_RATIO = 0.5
_HEALTH_DAY_MS = 24 * 60 * 60 * 1000
PRESENCE_ONLINE_MS = 2 * 60 * 1000
PRESENCE_SLOW_MS = 10 * 60 * 1000
_PRESENCE_MIN_MS = 60 * 1000
LIVE_WORK_WINDOW_MS = 10 * 60 * 1000
MAX_CLOCK_SKEW_MS = 2 * 60 * 1000
STUCK_ELIGIBLE_TASK_STATUSES = frozenset({"dispatched", "accepted", "running"})
STALLED_ASSIGNMENT_MS = 60 * 60 * 1000
DEFAULT_NO_PROGRESS_WARN_MIN = 30
DEFAULT_NO_PROGRESS_INBOX_MIN = 120
DEFAULT_AREA_NAME = "전체"
DEFAULT_AREA_GLOBS = ["**"]
VALID_PRIORITIES = frozenset({"P0", "P1", "P2"})
VALID_THREAD_KINDS = frozenset({"risk", "agreement", "blocker", "decision"})
VALID_THREAD_SEVERITIES = frozenset({"info", "warn", "critical"})
VALID_THREAD_STATUSES = frozenset({"open", "needs_human", "resolved", "deferred"})
VALID_BRANCH_MODES = frozenset({"two_tier", "direct"})
VALID_PROJECT_STATUSES = frozenset({"active", "paused", "archived"})
VALID_MERGE_STRATEGIES = frozenset({"squash", "merge", "rebase"})
OWNER_PERSON_ID = "owner"
OWNER_DISPLAY_NAME = "대표"
VALID_ASSIGNEE_KINDS = frozenset({"agent", "human"})
HUMAN_THREAD_AUTHOR_NAMES = frozenset({"human", "user", "pm", "owner", "system"})

REPO_PATTERN = re.compile(r"^[A-Za-z0-9._-]+/[A-Za-z0-9._-]+$")
PROJECT_ID_PATTERN = re.compile(r"^[A-Za-z0-9._-]+$")


class ConflictError(ValueError):
    """Raised when creating/updating a resource violates uniqueness constraints."""

SEVERITY_RANK = {"critical": 0, "warn": 1, "info": 2}
PRIORITY_RANK = {"P0": 0, "P1": 1, "P2": 2}

TARGET_HEAD_HINT = "git rev-parse HEAD의 커밋을 target_head로 알려 주세요"
FORK_ID_SKIP_NOTICE = "fork_id를 적지 않았어요. claim_task로 이 할일을 먼저 맡아 주세요"
TARGET_HEAD_SKIP_NOTICE = "target_head를 적지 않았어요. claim_task로 이 할일을 먼저 맡아 주세요"
TARGET_HEAD_LOCKED_STATUSES = frozenset({"verified", "done", "cancelled", "human_closed"})


def target_head_stage_for_status(status: str | None) -> str:
    """Return 'verifying' when in verifying stage, otherwise 'work'."""
    return "verifying" if status == "verifying" else "work"


def downgrade_target_head_stage(
    old_status: str | None,
    new_status: str | None,
    existing_stage: str | None,
    existing_source: str | None,
) -> str | None:
    """Lower target_head_stage to 'work' when leaving verifying/verified for a working state."""
    if (
        old_status in ("verifying", "verified")
        and new_status not in ("verifying", *TARGET_HEAD_LOCKED_STATUSES)
        and existing_source != "human"
        and existing_stage == "verifying"
    ):
        return "work"
    return existing_stage


def is_meaningful_target_head(val: Any) -> str | None:
    """Return trimmed target_head if meaningful; empty or 'no-code' (case-insensitive) -> None."""
    if not isinstance(val, str):
        return None
    s = val.strip()
    if not s or s.lower() == "no-code":
        return None
    return s


def needs_target_head_hint(task: dict[str, Any]) -> bool:
    """Return True when fork_id is set without a meaningful (or verifying-stage) target_head."""
    if not _non_empty_trimmed(task.get("fork_id")):
        return False
    if is_meaningful_target_head(task.get("target_head")) is None:
        return True
    return (
        task.get("status") == "verifying"
        and task.get("target_head_stage") != "verifying"
        and task.get("target_head_source") != "human"
    )


def _cleared_link_fields(
    existing_head: str | None,
    existing_source: str | None,
    existing_host: str | None,
    existing_at: int | None,
    existing_stage: str | None = None,
) -> tuple[None, None, None, str | None, str | None, str | None, int | None, str | None]:
    """Return cleared fork_id metadata and target_head metadata preserving human-set values."""
    if existing_source == "human":
        return (
            None,
            None,
            None,
            existing_head,
            existing_source,
            existing_host,
            existing_at,
            existing_stage,
        )
    return None, None, None, None, None, None, None, None


def resolve_target_head_update(
    *,
    existing_head: str | None,
    existing_source: str | None,
    existing_host: str | None,
    existing_at: int | None,
    existing_stage: str | None = None,
    existing_status: str,
    target_status: str | None = None,
    incoming_target_head: Any,
    is_human: bool,
    host_id: str | None,
    ts: int,
    allow_human_clear: bool = True,
) -> tuple[str | None, str | None, str | None, int | None, str | None, dict[str, Any] | None]:
    """Compute next target_head metadata fields and optional target_head_updated audit detail."""
    new_head = is_meaningful_target_head(incoming_target_head)
    clean_host = _non_empty_trimmed(host_id)
    source = "human" if is_human else "agent"

    if new_head is None:
        if is_human and allow_human_clear:
            if (
                existing_head is not None
                or existing_source is not None
                or existing_stage is not None
            ):
                audit = (
                    {
                        "previous": existing_head,
                        "next": None,
                        "source": source,
                        "host_id": clean_host,
                    }
                    if existing_head is not None
                    else None
                )
                return None, None, None, None, None, audit
        return existing_head, existing_source, existing_host, existing_at, existing_stage, None

    if not is_human:
        if existing_source == "human":
            return existing_head, existing_source, existing_host, existing_at, existing_stage, None
        if existing_status in TARGET_HEAD_LOCKED_STATUSES:
            return existing_head, existing_source, existing_host, existing_at, existing_stage, None
        if existing_host and clean_host and existing_host != clean_host:
            return existing_head, existing_source, existing_host, existing_at, existing_stage, None

    effective_status = target_status if target_status is not None else existing_status
    next_stage = target_head_stage_for_status(effective_status)
    if (
        new_head == existing_head
        and existing_source == source
        and existing_stage == "verifying"
        and next_stage == "work"
    ):
        next_stage = "verifying"

    changed = (
        new_head != existing_head
        or existing_source != source
        or existing_stage != next_stage
    )
    if not changed:
        return existing_head, existing_source, existing_host, existing_at, existing_stage, None

    existing_meaningful = is_meaningful_target_head(existing_head)
    audit = (
        {
            "previous": existing_meaningful,
            "next": new_head,
            "source": source,
            "host_id": clean_host,
        }
        if existing_meaningful is not None and existing_meaningful != new_head
        else None
    )
    return new_head, source, clean_host, ts, next_stage, audit


SCHEMA_SQL = """
CREATE TABLE IF NOT EXISTS projects (
  project_id     TEXT PRIMARY KEY,
  name           TEXT NOT NULL DEFAULT '',
  description    TEXT NOT NULL DEFAULT '',
  repo           TEXT NOT NULL UNIQUE,
  default_branch TEXT NOT NULL DEFAULT 'main',
  status         TEXT NOT NULL DEFAULT 'active',
  deploy_env     TEXT NOT NULL DEFAULT '',
  deploy_url     TEXT NOT NULL DEFAULT '',
  ci_ready       INTEGER NOT NULL DEFAULT 0,
  ruleset_ready  INTEGER NOT NULL DEFAULT 0,
  drift_warn_n   INTEGER NOT NULL DEFAULT 20,
  merge_strategy TEXT NOT NULL DEFAULT 'squash',
  created_at     INTEGER NOT NULL,
  updated_at     INTEGER
);

CREATE TABLE IF NOT EXISTS milestones (
  milestone_id      TEXT PRIMARY KEY,
  project_id        TEXT NOT NULL REFERENCES projects(project_id),
  title             TEXT NOT NULL,
  goal_criteria     TEXT NOT NULL,
  start_at          INTEGER,
  due_at            INTEGER,
  status            TEXT NOT NULL DEFAULT 'planned',
  sort_order        INTEGER NOT NULL DEFAULT 0,
  last_broadcast_at INTEGER,
  notified_count    INTEGER NOT NULL DEFAULT 0,
  created_at        INTEGER NOT NULL,
  updated_at        INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS devices (
  host_id        TEXT PRIMARY KEY,
  display_name   TEXT NOT NULL,
  tailscale_ip   TEXT,
  token_hash     TEXT NOT NULL,
  status         TEXT NOT NULL DEFAULT 'active',
  last_seen_at   INTEGER,
  created_at     INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS members (
  peer_id        TEXT PRIMARY KEY,
  host_id        TEXT NOT NULL REFERENCES devices(host_id),
  agent_id       TEXT NOT NULL,
  display_name   TEXT NOT NULL,
  role           TEXT NOT NULL DEFAULT 'coder',
  skills         TEXT NOT NULL DEFAULT '[]',
  capacity       INTEGER NOT NULL DEFAULT 1,
  active         INTEGER NOT NULL DEFAULT 1,
  created_at     INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS areas (
  area_id         TEXT PRIMARY KEY,
  project_id      TEXT NOT NULL REFERENCES projects(project_id),
  name            TEXT NOT NULL,
  scope_globs     TEXT NOT NULL,
  branch          TEXT NOT NULL,
  branch_mode     TEXT NOT NULL DEFAULT 'two_tier',
  owner_host_id   TEXT REFERENCES devices(host_id),
  base_commit     TEXT NOT NULL,
  merge_order     TEXT NOT NULL DEFAULT '[]',
  branch_state    TEXT NOT NULL DEFAULT 'provisioned',
  head_sha        TEXT,
  ahead_by        INTEGER NOT NULL DEFAULT 0,
  behind_by       INTEGER NOT NULL DEFAULT 0,
  open_pr_number  INTEGER,
  ci_status       TEXT,
  mergeable_state TEXT,
  area_violation  INTEGER NOT NULL DEFAULT 0,
  last_synced_at  INTEGER,
  approved_by     TEXT,
  approved_at     INTEGER,
  created_at      INTEGER NOT NULL,
  UNIQUE(project_id, name)
);

CREATE TABLE IF NOT EXISTS tasks (
  task_id        TEXT PRIMARY KEY,
  project_id     TEXT NOT NULL REFERENCES projects(project_id),
  milestone_id   TEXT REFERENCES milestones(milestone_id),
  area_id        TEXT NOT NULL REFERENCES areas(area_id),
  parent_task_id TEXT REFERENCES tasks(task_id),
  title          TEXT NOT NULL,
  priority       TEXT NOT NULL DEFAULT 'P1',
  start_at       INTEGER,
  due_at         INTEGER,
  depends_on     TEXT NOT NULL DEFAULT '[]',
  sort_order     INTEGER NOT NULL DEFAULT 0,
  assignee_id    TEXT REFERENCES members(peer_id),
  assignee_kind  TEXT NOT NULL DEFAULT 'agent',
  assignee_person_id TEXT,
  verifier_id    TEXT REFERENCES members(peer_id),
  status         TEXT NOT NULL DEFAULT 'queued',
  attempt        INTEGER NOT NULL DEFAULT 0,
  broker_msg_id  INTEGER,
  fork_id        TEXT,
  fork_id_host   TEXT,
  fork_id_at     INTEGER,
  target_head    TEXT,
  target_head_source TEXT,
  target_head_host TEXT,
  target_head_at INTEGER,
  target_head_stage TEXT,
  branch         TEXT,
  pr_number      INTEGER,
  merge_sha      TEXT,
  lease_until    INTEGER,
  last_heartbeat INTEGER,
  last_progress_at INTEGER,
  reworks        INTEGER NOT NULL DEFAULT 0,
  close_reason   TEXT,
  created_by     TEXT NOT NULL,
  created_at     INTEGER NOT NULL,
  updated_at     INTEGER NOT NULL,
  proposed_by_person_id TEXT,
  approved_at    INTEGER,
  version        INTEGER NOT NULL DEFAULT 1
);

CREATE TABLE IF NOT EXISTS evidence (
  evidence_id       TEXT PRIMARY KEY,
  idempotency_key   TEXT NOT NULL UNIQUE,
  task_id           TEXT NOT NULL REFERENCES tasks(task_id),
  fork_id           TEXT NOT NULL,
  fork_status       TEXT NOT NULL,
  target_head       TEXT NOT NULL,
  decision          TEXT NOT NULL,
  producer_model    TEXT,
  merge_danger_door TEXT,
  merge_danger_rad  TEXT,
  reporter_host_id  TEXT NOT NULL REFERENCES devices(host_id),
  reporter_peer_id  TEXT NOT NULL,
  verdict_sha256    TEXT NOT NULL,
  payload_path      TEXT NOT NULL,
  valid             INTEGER NOT NULL,
  reject_reason     TEXT,
  reported_at       INTEGER NOT NULL,
  received_at       INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS task_audit (
  seq       INTEGER PRIMARY KEY AUTOINCREMENT,
  task_id   TEXT NOT NULL,
  at        INTEGER NOT NULL,
  actor     TEXT NOT NULL,
  event     TEXT NOT NULL,
  detail    TEXT
);

CREATE TABLE IF NOT EXISTS milestone_audit (
  id           INTEGER PRIMARY KEY AUTOINCREMENT,
  milestone_id TEXT NOT NULL,
  field        TEXT NOT NULL,
  old_value    TEXT,
  new_value    TEXT,
  actor        TEXT NOT NULL,
  at           INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS threads (
  thread_id      TEXT PRIMARY KEY,
  project_id     TEXT NOT NULL REFERENCES projects(project_id),
  area_id        TEXT REFERENCES areas(area_id),
  related_areas  TEXT NOT NULL DEFAULT '[]',
  milestone_id   TEXT REFERENCES milestones(milestone_id),
  task_id        TEXT REFERENCES tasks(task_id),
  kind           TEXT NOT NULL,
  severity       TEXT NOT NULL DEFAULT 'warn',
  status         TEXT NOT NULL DEFAULT 'open',
  title          TEXT NOT NULL,
  created_by     TEXT NOT NULL,
  resolution     TEXT,
  decided_by     TEXT,
  decided_at     INTEGER,
  created_at     INTEGER NOT NULL,
  updated_at     INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS thread_comments (
  comment_id     TEXT PRIMARY KEY,
  thread_id      TEXT NOT NULL REFERENCES threads(thread_id),
  author         TEXT NOT NULL,
  body           TEXT NOT NULL,
  mentions       TEXT NOT NULL DEFAULT '[]',
  evidence_ref   TEXT,
  created_at     INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_milestones_project ON milestones(project_id);
CREATE INDEX IF NOT EXISTS idx_members_host ON members(host_id);
CREATE INDEX IF NOT EXISTS idx_areas_project ON areas(project_id);
CREATE INDEX IF NOT EXISTS idx_tasks_project ON tasks(project_id);
CREATE INDEX IF NOT EXISTS idx_tasks_milestone ON tasks(milestone_id);
CREATE INDEX IF NOT EXISTS idx_tasks_area ON tasks(area_id);
CREATE INDEX IF NOT EXISTS idx_tasks_assignee_status ON tasks(assignee_id, status);
CREATE INDEX IF NOT EXISTS idx_tasks_status ON tasks(status);
CREATE INDEX IF NOT EXISTS idx_task_audit_task ON task_audit(task_id, seq);
CREATE INDEX IF NOT EXISTS idx_milestone_audit_ms ON milestone_audit(milestone_id, id);
CREATE INDEX IF NOT EXISTS idx_threads_project ON threads(project_id);
CREATE INDEX IF NOT EXISTS idx_threads_area ON threads(area_id);
CREATE INDEX IF NOT EXISTS idx_threads_status ON threads(status);
CREATE INDEX IF NOT EXISTS idx_thread_comments_thread ON thread_comments(thread_id, created_at);

CREATE TABLE IF NOT EXISTS idempotency_keys (
  scope         TEXT NOT NULL,
  key           TEXT NOT NULL,
  request_hash  TEXT NOT NULL,
  status_code   INTEGER NOT NULL,
  response_json TEXT NOT NULL,
  created_at    INTEGER NOT NULL,
  PRIMARY KEY (scope, key)
);
"""


def now_ms() -> int:
    """Return current UTC epoch timestamp in milliseconds."""
    return int(time.time() * 1000)


def _encode_base32(value: int, length: int) -> str:
    chars = []
    for _ in range(length):
        chars.append(CROCKFORD_BASE32[value & 31])
        value >>= 5
    return "".join(reversed(chars))


def new_id(prefix: str = "") -> str:
    """Generate a ULID-like lexicographically sortable identifier."""
    ts = now_ms() & ((1 << 48) - 1)
    rand_bits = int.from_bytes(os.urandom(10), "big")
    ulid = _encode_base32(ts, 10) + _encode_base32(rand_bits, 16)
    return f"{prefix}{ulid}" if prefix else ulid


def connect(db_path: str | Path) -> sqlite3.Connection:
    """Open a SQLite connection configured for WAL mode and foreign keys."""
    path_str = str(db_path)
    if path_str != ":memory:":
        Path(path_str).parent.mkdir(parents=True, exist_ok=True)
    conn = sqlite3.connect(
        path_str,
        timeout=15.0,
        isolation_level=None,
        check_same_thread=False,
    )
    conn.row_factory = sqlite3.Row
    conn.execute("PRAGMA journal_mode=WAL;")
    conn.execute("PRAGMA foreign_keys=ON;")
    conn.execute("PRAGMA busy_timeout=5000;")
    return conn


def init_db(conn: sqlite3.Connection) -> None:
    """Create all 10 tables and indexes if they do not exist."""
    conn.execute("PRAGMA journal_mode=WAL;")
    conn.execute("PRAGMA foreign_keys=ON;")
    conn.executescript(SCHEMA_SQL)
    proj_cols = {
        row["name"]
        for row in conn.execute("PRAGMA table_info(projects)").fetchall()
    }
    if "name" not in proj_cols:
        conn.execute("ALTER TABLE projects ADD COLUMN name TEXT NOT NULL DEFAULT ''")
    if "description" not in proj_cols:
        conn.execute(
            "ALTER TABLE projects ADD COLUMN description TEXT NOT NULL DEFAULT ''"
        )
    if "status" not in proj_cols:
        conn.execute(
            "ALTER TABLE projects ADD COLUMN status TEXT NOT NULL DEFAULT 'active'"
        )
    if "deploy_env" not in proj_cols:
        conn.execute(
            "ALTER TABLE projects ADD COLUMN deploy_env TEXT NOT NULL DEFAULT ''"
        )
    if "deploy_url" not in proj_cols:
        conn.execute(
            "ALTER TABLE projects ADD COLUMN deploy_url TEXT NOT NULL DEFAULT ''"
        )
    if "ruleset_ready" not in proj_cols:
        conn.execute(
            "ALTER TABLE projects ADD COLUMN ruleset_ready INTEGER NOT NULL DEFAULT 0"
        )
    if "merge_strategy" not in proj_cols:
        conn.execute(
            "ALTER TABLE projects ADD COLUMN merge_strategy TEXT NOT NULL DEFAULT 'squash'"
        )
    if "updated_at" not in proj_cols:
        conn.execute("ALTER TABLE projects ADD COLUMN updated_at INTEGER")
    ms_cols = {
        row["name"]
        for row in conn.execute("PRAGMA table_info(milestones)").fetchall()
    }
    if "start_at" not in ms_cols:
        conn.execute("ALTER TABLE milestones ADD COLUMN start_at INTEGER")
    if "sort_order" not in ms_cols:
        conn.execute(
            "ALTER TABLE milestones ADD COLUMN sort_order INTEGER NOT NULL DEFAULT 0"
        )
    if "last_broadcast_at" not in ms_cols:
        conn.execute("ALTER TABLE milestones ADD COLUMN last_broadcast_at INTEGER")
    if "notified_count" not in ms_cols:
        conn.execute(
            "ALTER TABLE milestones ADD COLUMN notified_count INTEGER NOT NULL DEFAULT 0"
        )
    task_cols = {
        row["name"]
        for row in conn.execute("PRAGMA table_info(tasks)").fetchall()
    }
    if "start_at" not in task_cols:
        conn.execute("ALTER TABLE tasks ADD COLUMN start_at INTEGER")
    if "sort_order" not in task_cols:
        conn.execute(
            "ALTER TABLE tasks ADD COLUMN sort_order INTEGER NOT NULL DEFAULT 0"
        )
    if "proposed_by_person_id" not in task_cols:
        conn.execute("ALTER TABLE tasks ADD COLUMN proposed_by_person_id TEXT")
    if "approved_at" not in task_cols:
        conn.execute("ALTER TABLE tasks ADD COLUMN approved_at INTEGER")
    if "version" not in task_cols:
        conn.execute(
            "ALTER TABLE tasks ADD COLUMN version INTEGER NOT NULL DEFAULT 1"
        )
    if "assignee_kind" not in task_cols:
        conn.execute(
            "ALTER TABLE tasks ADD COLUMN assignee_kind TEXT NOT NULL DEFAULT 'agent'"
        )
    if "assignee_person_id" not in task_cols:
        conn.execute("ALTER TABLE tasks ADD COLUMN assignee_person_id TEXT")
    for col_name, col_type in (
        ("fork_id_host", "TEXT"),
        ("fork_id_at", "INTEGER"),
        ("target_head_source", "TEXT"),
        ("target_head_host", "TEXT"),
        ("target_head_at", "INTEGER"),
        ("target_head_stage", "TEXT"),
        ("last_progress_at", "INTEGER"),
    ):
        if col_name not in task_cols:
            conn.execute(f"ALTER TABLE tasks ADD COLUMN {col_name} {col_type}")
    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_tasks_assignee_person ON tasks(assignee_person_id, status)"
    )
    conn.execute("PRAGMA foreign_keys=ON;")


@contextmanager
def transaction(conn: sqlite3.Connection) -> Iterator[sqlite3.Connection]:
    """Run a block inside a single atomic SQLite transaction."""
    if conn.in_transaction:
        sp = f"sp_{os.urandom(4).hex()}"
        conn.execute(f"SAVEPOINT {sp}")
        try:
            yield conn
            conn.execute(f"RELEASE SAVEPOINT {sp}")
        except Exception:
            conn.execute(f"ROLLBACK TO SAVEPOINT {sp}")
            conn.execute(f"RELEASE SAVEPOINT {sp}")
            raise
    else:
        conn.execute("BEGIN IMMEDIATE")
        try:
            yield conn
            conn.execute("COMMIT")
        except Exception:
            conn.execute("ROLLBACK")
            raise


def _parse_json(raw: Any, default: Any) -> Any:
    if raw is None:
        return default
    if isinstance(raw, (list, dict)):
        return raw
    try:
        return json.loads(raw)
    except (TypeError, ValueError):
        return default


def _normalize_glob(pattern: str) -> str:
    p = pattern.strip().replace("\\", "/")
    while p.startswith("./"):
        p = p[2:]
    p = re.sub(r"/+", "/", p)
    if len(p) > 1 and p.endswith("/"):
        p = p.rstrip("/")
    return p


def _static_prefix(pattern: str) -> str:
    """Return the path prefix before the first glob metacharacter."""
    idx = len(pattern)
    for ch in ("*", "?", "["):
        pos = pattern.find(ch)
        if pos != -1 and pos < idx:
            idx = pos
    prefix = pattern[:idx]
    if idx < len(pattern):
        # Trim to last slash boundary if metacharacter is inside a segment
        if "/" in prefix:
            prefix = prefix.rsplit("/", 1)[0]
        else:
            prefix = ""
    return prefix.rstrip("/")


def _is_dir_prefix(parent: str, child: str) -> bool:
    if not parent:
        return True
    return child == parent or child.startswith(parent + "/")


def globs_overlap(glob_a: str, glob_b: str) -> bool:
    """Conservative static overlap check between two path glob patterns."""
    a = _normalize_glob(glob_a)
    b = _normalize_glob(glob_b)
    if not a or not b:
        return False
    if a == b:
        return True

    # Root-level catch-all patterns overlap everything
    if a in ("*", "**", "**/*") or b in ("*", "**", "**/*"):
        return True

    pa = _static_prefix(a)
    pb = _static_prefix(b)

    # Check if either pattern is a recursive/wildcard scope covering the other's prefix
    a_has_wild = any(ch in a for ch in ("*", "?", "["))
    b_has_wild = any(ch in b for ch in ("*", "?", "["))

    if a_has_wild and _is_dir_prefix(pa, pb):
        return True
    if b_has_wild and _is_dir_prefix(pb, pa):
        return True
    return False


def _default_project_id(conn: sqlite3.Connection) -> str | None:
    row = conn.execute(
        "SELECT project_id FROM projects ORDER BY created_at ASC LIMIT 1"
    ).fetchone()
    return row["project_id"] if row else None


def _resolve_area_row(
    conn: sqlite3.Connection, area_ref: str, project_id: str | None = None
) -> sqlite3.Row | None:
    row = conn.execute("SELECT * FROM areas WHERE area_id = ?", (area_ref,)).fetchone()
    if row is not None:
        return row
    if project_id:
        return conn.execute(
            "SELECT * FROM areas WHERE project_id = ? AND name = ?",
            (project_id, area_ref),
        ).fetchone()
    return conn.execute("SELECT * FROM areas WHERE name = ?", (area_ref,)).fetchone()


def _validate_repo(raw_repo: Any) -> str:
    repo = str(raw_repo or "").strip()
    if not REPO_PATTERN.match(repo):
        raise ValueError("repo must be in 'owner/name' format.")
    owner, name = repo.split("/", 1)
    if owner in (".", "..") or name in (".", ".."):
        raise ValueError("repo must be in 'owner/name' format.")
    return repo


def _slugify_project_id(repo: str) -> str:
    repo_name = repo.split("/", 1)[1].lower()
    slug = re.sub(r"[^a-z0-9-]+", "-", repo_name)
    slug = re.sub(r"-+", "-", slug).strip("-")
    if not slug:
        raise ValueError(f"Could not derive a valid project_id slug from repo: {repo}")
    return slug


def _parse_bool_flag(value: Any, field: str, default: int = 0) -> int:
    if value is None or value == "":
        return default
    if isinstance(value, bool):
        return 1 if value else 0
    if isinstance(value, int) and value in (0, 1):
        return value
    if isinstance(value, str):
        low = value.strip().lower()
        if low in ("1", "true", "yes"):
            return 1
        if low in ("0", "false", "no"):
            return 0
    raise ValueError(f"{field} must be a boolean or 0/1.")


def _parse_drift_warn_n(value: Any, default: int = 20) -> int:
    if value is None or value == "":
        return default
    if isinstance(value, bool):
        raise ValueError("drift_warn_n must be an integer >= 1.")
    try:
        parsed = int(value)
    except (TypeError, ValueError) as exc:
        raise ValueError("drift_warn_n must be an integer >= 1.") from exc
    if parsed < 1:
        raise ValueError("drift_warn_n must be >= 1.")
    return parsed


def _is_unapproved_proposal(task: sqlite3.Row | dict[str, Any]) -> bool:
    """Return True when a task row is an unapproved member proposal."""
    keys = task.keys()
    if "proposed_by_person_id" not in keys:
        return False
    proposed_by = task["proposed_by_person_id"]
    if not proposed_by or not str(proposed_by).strip():
        return False
    approved_at = task["approved_at"] if "approved_at" in keys else None
    return approved_at is None


def _counts_toward_progress(task: sqlite3.Row | dict[str, Any]) -> bool:
    """Return True when a task belongs in progress denominators."""
    return task["status"] != "cancelled" and not _is_unapproved_proposal(task)


def _project_summary(conn: sqlite3.Connection, project_id: str) -> dict[str, int]:
    milestone_count = int(
        conn.execute(
            "SELECT COUNT(*) AS cnt FROM milestones WHERE project_id = ?",
            (project_id,),
        ).fetchone()["cnt"]
    )
    area_rows = conn.execute(
        "SELECT branch_state, area_violation, open_pr_number FROM areas WHERE project_id = ?",
        (project_id,),
    ).fetchall()
    area_count = len(area_rows)
    drift_count = sum(
        1 for a in area_rows if a["branch_state"] == "drift_warn" or a["area_violation"]
    )

    task_rows = conn.execute(
        """
        SELECT t.status, t.pr_number, t.lease_until, t.last_heartbeat, t.updated_at,
               t.proposed_by_person_id, t.approved_at,
               t.assignee_id, t.assignee_kind, t.assignee_person_id,
               d.last_seen_at AS _assignee_device_last_seen_at,
               d.status AS _assignee_device_status
        FROM tasks t
        LEFT JOIN members m ON m.peer_id = t.assignee_id
        LEFT JOIN devices d ON d.host_id = m.host_id
        WHERE t.project_id = ?
        """,
        (project_id,),
    ).fetchall()
    current_ms = now_ms()
    countable_tasks = [t for t in task_rows if _counts_toward_progress(t)]
    task_total = len(countable_tasks)
    task_done = sum(1 for t in countable_tasks if t["status"] in DONE_PROGRESS_STATUSES)
    task_running = sum(
        1 for t in countable_tasks if t["status"] in ACTIVE_TASK_STATUSES
    )
    task_live_running = 0
    task_live_verifying = 0
    task_stale_active = 0
    task_quiet_device = 0
    for t in countable_tasks:
        st = t["status"]
        pres_info = _task_device_presence_info(
            st,
            t["assignee_id"],
            t["_assignee_device_last_seen_at"],
            t["_assignee_device_status"],
            current_ms,
            assignee_kind=t["assignee_kind"],
            assignee_person_id=t["assignee_person_id"],
        )
        is_quiet_stuck = not is_human_assignee(t) and pres_info["maybe_stuck"]
        if is_quiet_stuck:
            task_quiet_device += 1
        if st not in ("running", "verifying"):
            continue
        lease_live = (
            t["lease_until"] is not None and int(t["lease_until"]) > current_ms
        )
        heartbeat_live = is_fresh_liveness_ts(t["last_heartbeat"], current_ms)
        updated_live = is_fresh_liveness_ts(t["updated_at"], current_ms)
        if not is_quiet_stuck and (lease_live or heartbeat_live or updated_live):
            if st == "running":
                task_live_running += 1
            else:
                task_live_verifying += 1
        else:
            task_stale_active += 1
    task_live_working = task_live_running + task_live_verifying
    task_blocked = sum(1 for t in countable_tasks if t["status"] == "blocked")

    open_prs: set[int] = set()
    for a in area_rows:
        if a["open_pr_number"] is not None and a["branch_state"] != "merged":
            open_prs.add(int(a["open_pr_number"]))
    for t in task_rows:
        if t["pr_number"] is not None and t["status"] not in CLOSED_TASK_STATUSES:
            open_prs.add(int(t["pr_number"]))

    inbox_count = len(list_inbox(conn, project_id=project_id))
    pct = round((task_done / task_total) * 100) if task_total > 0 else 0

    return {
        "milestone_count": milestone_count,
        "area_count": area_count,
        "task_total": task_total,
        "task_done": task_done,
        "task_running": task_running,
        "task_live_running": task_live_running,
        "task_live_verifying": task_live_verifying,
        "task_live_working": task_live_working,
        "task_stale_active": task_stale_active,
        "task_quiet_device": task_quiet_device,
        "task_blocked": task_blocked,
        "open_pr_count": len(open_prs),
        "inbox_count": inbox_count,
        "drift_count": drift_count,
        "pct": pct,
    }


def _enrich_project_row(conn: sqlite3.Connection, row: sqlite3.Row) -> dict[str, Any]:
    d = dict(row)
    pid = d["project_id"]
    d["name"] = (d.get("name") or "").strip() or pid
    d["description"] = d.get("description") or ""
    d["status"] = d.get("status") or "active"
    d["deploy_env"] = d.get("deploy_env") or ""
    d["deploy_url"] = d.get("deploy_url") or ""
    d["ci_ready"] = int(d.get("ci_ready") or 0)
    d["ruleset_ready"] = int(d.get("ruleset_ready") or 0)
    d["drift_warn_n"] = int(d.get("drift_warn_n") or 20)
    d["merge_strategy"] = d.get("merge_strategy") or "squash"
    d["summary"] = _project_summary(conn, pid)
    return d


def list_projects(
    conn: sqlite3.Connection, include_archived: bool = False
) -> list[dict[str, Any]]:
    if include_archived:
        rows = conn.execute("SELECT * FROM projects ORDER BY created_at ASC").fetchall()
    else:
        rows = conn.execute(
            "SELECT * FROM projects WHERE status != 'archived' ORDER BY created_at ASC"
        ).fetchall()
    return [_enrich_project_row(conn, r) for r in rows]


def get_project(conn: sqlite3.Connection, project_id: str) -> dict[str, Any] | None:
    row = conn.execute(
        "SELECT * FROM projects WHERE project_id = ?", (project_id,)
    ).fetchone()
    if row is None:
        return None
    return _enrich_project_row(conn, row)


def create_project(conn: sqlite3.Connection, data: dict[str, Any]) -> dict[str, Any]:
    repo = _validate_repo(data.get("repo"))

    raw_pid = data.get("project_id")
    if raw_pid is not None and str(raw_pid).strip():
        project_id = str(raw_pid).strip()
        if not PROJECT_ID_PATTERN.match(project_id) or project_id in (".", ".."):
            raise ValueError(f"Invalid project_id: {project_id}")
    else:
        project_id = _slugify_project_id(repo)

    if conn.execute(
        "SELECT 1 FROM projects WHERE project_id = ?", (project_id,)
    ).fetchone():
        raise ConflictError(f"Project already exists: {project_id}")
    if conn.execute("SELECT 1 FROM projects WHERE repo = ?", (repo,)).fetchone():
        raise ConflictError(f"Repository already registered: {repo}")

    name = (str(data.get("name") or "")).strip() or project_id
    description = (str(data.get("description") or "")).strip()
    default_branch = (str(data.get("default_branch") or "main")).strip()
    if not default_branch:
        raise ValueError("default_branch cannot be empty.")

    status = (str(data.get("status") or "active")).strip()
    if status not in VALID_PROJECT_STATUSES:
        raise ValueError(f"Invalid project status: {status}")

    deploy_env = (str(data.get("deploy_env") or "")).strip()
    deploy_url = (str(data.get("deploy_url") or "")).strip()
    ci_ready = _parse_bool_flag(data.get("ci_ready"), "ci_ready", default=0)
    ruleset_ready = _parse_bool_flag(
        data.get("ruleset_ready"), "ruleset_ready", default=0
    )
    drift_warn_n = _parse_drift_warn_n(data.get("drift_warn_n"), default=20)

    merge_strategy = (str(data.get("merge_strategy") or "squash")).strip()
    if merge_strategy not in VALID_MERGE_STRATEGIES:
        raise ValueError(f"Invalid merge_strategy: {merge_strategy}")

    ts = now_ms()
    with transaction(conn):
        conn.execute(
            """
            INSERT INTO projects (
                project_id, name, description, repo, default_branch, status,
                deploy_env, deploy_url, ci_ready, ruleset_ready, drift_warn_n,
                merge_strategy, created_at, updated_at
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
            """,
            (
                project_id,
                name,
                description,
                repo,
                default_branch,
                status,
                deploy_env,
                deploy_url,
                ci_ready,
                ruleset_ready,
                drift_warn_n,
                merge_strategy,
                ts,
                ts,
            ),
        )
        _ensure_default_all_area(
            conn, project_id, default_branch=default_branch, ts=ts
        )

    created = get_project(conn, project_id)
    assert created is not None
    return created


def update_project(
    conn: sqlite3.Connection, project_id: str, data: dict[str, Any]
) -> dict[str, Any]:
    existing = conn.execute(
        "SELECT * FROM projects WHERE project_id = ?", (project_id,)
    ).fetchone()
    if existing is None:
        raise LookupError(f"Project not found: {project_id}")

    updates: dict[str, Any] = {}

    if "name" in data:
        updates["name"] = (str(data.get("name") or "")).strip() or project_id

    if "description" in data:
        updates["description"] = (str(data.get("description") or "")).strip()

    if "repo" in data:
        repo = _validate_repo(data.get("repo"))
        dup = conn.execute(
            "SELECT project_id FROM projects WHERE repo = ? AND project_id != ?",
            (repo, project_id),
        ).fetchone()
        if dup is not None:
            raise ConflictError(f"Repository already registered: {repo}")
        updates["repo"] = repo

    if "default_branch" in data:
        default_branch = (str(data.get("default_branch") or "")).strip()
        if not default_branch:
            raise ValueError("default_branch cannot be empty.")
        updates["default_branch"] = default_branch

    if "status" in data:
        status = (str(data.get("status") or "")).strip()
        if status not in VALID_PROJECT_STATUSES:
            raise ValueError(f"Invalid project status: {status}")
        updates["status"] = status

    if "deploy_env" in data:
        updates["deploy_env"] = (str(data.get("deploy_env") or "")).strip()

    if "deploy_url" in data:
        updates["deploy_url"] = (str(data.get("deploy_url") or "")).strip()

    if "ci_ready" in data:
        updates["ci_ready"] = _parse_bool_flag(data.get("ci_ready"), "ci_ready")

    if "ruleset_ready" in data:
        updates["ruleset_ready"] = _parse_bool_flag(
            data.get("ruleset_ready"), "ruleset_ready"
        )

    if "drift_warn_n" in data:
        raw_drift = data.get("drift_warn_n")
        if raw_drift is None or raw_drift == "":
            raise ValueError("drift_warn_n must be >= 1.")
        updates["drift_warn_n"] = _parse_drift_warn_n(raw_drift)

    if "merge_strategy" in data:
        merge_strategy = (str(data.get("merge_strategy") or "")).strip()
        if merge_strategy not in VALID_MERGE_STRATEGIES:
            raise ValueError(f"Invalid merge_strategy: {merge_strategy}")
        updates["merge_strategy"] = merge_strategy

    ts = now_ms()
    updates["updated_at"] = ts
    set_clause = ", ".join(f"{col} = ?" for col in updates)
    params = list(updates.values()) + [project_id]

    with transaction(conn):
        conn.execute(f"UPDATE projects SET {set_clause} WHERE project_id = ?", params)

    updated = get_project(conn, project_id)
    assert updated is not None
    return updated


def archive_project(
    conn: sqlite3.Connection, project_id: str, hard: bool = False
) -> dict[str, Any]:
    existing = conn.execute(
        "SELECT * FROM projects WHERE project_id = ?", (project_id,)
    ).fetchone()
    if existing is None:
        raise LookupError(f"Project not found: {project_id}")

    if not hard:
        ts = now_ms()
        with transaction(conn):
            conn.execute(
                "UPDATE projects SET status = 'archived', updated_at = ? WHERE project_id = ?",
                (ts, project_id),
            )
        proj = get_project(conn, project_id)
        return {
            "ok": True,
            "project_id": project_id,
            "archived": True,
            "deleted": False,
            "project": proj,
        }

    task_cnt = int(
        conn.execute(
            "SELECT COUNT(*) AS cnt FROM tasks WHERE project_id = ?", (project_id,)
        ).fetchone()["cnt"]
    )
    if task_cnt > 0:
        raise ValueError(
            f"Cannot hard-delete project '{project_id}' while {task_cnt} task(s) exist."
        )

    with transaction(conn):
        conn.execute(
            "DELETE FROM thread_comments WHERE thread_id IN (SELECT thread_id FROM threads WHERE project_id = ?)",
            (project_id,),
        )
        conn.execute("DELETE FROM threads WHERE project_id = ?", (project_id,))
        conn.execute("DELETE FROM areas WHERE project_id = ?", (project_id,))
        conn.execute(
            "DELETE FROM milestone_audit WHERE milestone_id IN (SELECT milestone_id FROM milestones WHERE project_id = ?)",
            (project_id,),
        )
        conn.execute("DELETE FROM milestones WHERE project_id = ?", (project_id,))
        conn.execute("DELETE FROM projects WHERE project_id = ?", (project_id,))

    return {
        "ok": True,
        "project_id": project_id,
        "archived": False,
        "deleted": True,
    }


def _parse_optional_int(value: Any, field: str) -> int | None:
    if value is None or value == "":
        return None
    if isinstance(value, bool):
        raise ValueError(f"{field} must be an integer or null.")
    try:
        return int(value)
    except (TypeError, ValueError) as exc:
        raise ValueError(f"{field} must be an integer or null.") from exc


def _parse_sort_order(value: Any, default: int = 0) -> int:
    if value is None or value == "":
        return default
    if isinstance(value, bool):
        raise ValueError("sort_order must be an integer.")
    try:
        return int(value)
    except (TypeError, ValueError) as exc:
        raise ValueError("sort_order must be an integer.") from exc


def _validate_date_range(start_at: int | None, due_at: int | None) -> None:
    if start_at is not None and due_at is not None and start_at > due_at:
        raise ValueError("start_at cannot be greater than due_at.")


def is_fresh_liveness_ts(ts: int | str | None, now: int) -> bool:
    if ts is None or isinstance(ts, bool):
        return False
    if isinstance(ts, str) and not ts.strip():
        return False
    try:
        ts_val = int(ts)
    except (TypeError, ValueError):
        return False
    return (
        ts_val > 0
        and ts_val <= now + MAX_CLOCK_SKEW_MS
        and (now - ts_val) <= LIVE_WORK_WINDOW_MS
    )


def _is_human_assignee_fields(
    assignee_kind: str | None, assignee_person_id: str | None
) -> bool:
    if (assignee_kind or "").strip() == "human":
        return True
    return bool(isinstance(assignee_person_id, str) and assignee_person_id.strip())


def is_human_assignee(task: sqlite3.Row | dict[str, Any]) -> bool:
    """Return True when a task row or dict is assigned to a human."""
    keys = task.keys() if hasattr(task, "keys") else ()
    kind = task["assignee_kind"] if "assignee_kind" in keys else None
    person_id = task["assignee_person_id"] if "assignee_person_id" in keys else None
    return _is_human_assignee_fields(kind, person_id)


def _is_human_actor(actor: str | None) -> bool:
    return (actor or "").strip().lower() in HUMAN_THREAD_AUTHOR_NAMES


def is_task_human_assigned(conn: sqlite3.Connection, task_id: str) -> bool:
    """Return True when the given task row in SQLite is currently assigned to a human."""
    row = conn.execute(
        "SELECT assignee_kind, assignee_person_id FROM tasks WHERE task_id = ?",
        (task_id,),
    ).fetchone()
    if row is None:
        return False
    return _is_human_assignee_fields(row["assignee_kind"], row["assignee_person_id"])


def validate_human_person_id(
    conn: sqlite3.Connection, person_id: str, project_id: str
) -> str:
    """Validate a human assignee ID ('owner' or an active invited person)."""
    pid = (person_id or "").strip()
    if not pid:
        raise ValueError("사람 담당자 ID(assignee_person_id)를 입력해 주세요.")
    if pid == OWNER_PERSON_ID:
        return OWNER_PERSON_ID
    if _table_exists(conn, "people"):
        row = conn.execute(
            "SELECT status FROM people WHERE person_id = ?", (pid,)
        ).fetchone()
        if row is None:
            raise ValueError(f"등록되지 않은 사람입니다: {pid}")
        if row["status"] != "active":
            raise ValueError(f"제외된 사람에게는 할일을 맡길 수 없습니다: {pid}")
        if _table_exists(conn, "person_projects"):
            allowed = conn.execute(
                """
                SELECT 1
                FROM people p
                JOIN person_projects pp ON pp.person_id = p.person_id
                WHERE p.person_id = ? AND p.status = 'active' AND pp.project_id = ?
                """,
                (pid, project_id),
            ).fetchone()
            if allowed is None:
                raise ValueError(f"이 프로젝트에 접근할 수 없는 사람입니다: {pid}")
    return pid


def check_not_human_assigned(conn: sqlite3.Connection, task_id: str) -> None:
    """Raise ConflictError when a task is assigned to a human."""
    if _table_exists(conn, "people"):
        row = conn.execute(
            """
            SELECT t.assignee_kind, t.assignee_person_id, hp.display_name
            FROM tasks t
            LEFT JOIN people hp ON hp.person_id = t.assignee_person_id
            WHERE t.task_id = ?
            """,
            (task_id,),
        ).fetchone()
    else:
        row = conn.execute(
            """
            SELECT assignee_kind, assignee_person_id, NULL AS display_name
            FROM tasks
            WHERE task_id = ?
            """,
            (task_id,),
        ).fetchone()
    if row is None:
        return
    if not _is_human_assignee_fields(row["assignee_kind"], row["assignee_person_id"]):
        return
    pid = (row["assignee_person_id"] or "").strip()
    pname = (row["display_name"] or "").strip()
    if pid == OWNER_PERSON_ID:
        who = OWNER_DISPLAY_NAME
    elif pname:
        who = pname
    elif pid:
        who = pid
    else:
        who = "사람"
    raise ConflictError(
        f"Task {task_id} is assigned to a human ({who}); agents cannot claim it. "
        f"Call next_task for other work. "
        f"(사람 담당자 '{who}'에게 맡겨진 할일은 에이전트가 가져갈 수 없습니다. 다른 할일은 next_task로 받으세요.)"
    )


def _task_device_presence_info(
    status: str | None,
    assignee_id: str | None,
    device_last_seen_at: int | str | None,
    device_status: str | None,
    now: int,
    *,
    assignee_kind: str | None = None,
    assignee_person_id: str | None = None,
) -> dict[str, Any]:
    if (
        _is_human_assignee_fields(assignee_kind, assignee_person_id)
        or not assignee_id
        or device_status is None
    ):
        return {
            "device_presence": None,
            "device_silent": False,
            "device_silent_minutes": None,
            "maybe_stuck": False,
            "stuck_reason": None,
        }
    pres = compute_device_presence(
        device_last_seen_at, status=device_status, now=now
    )
    is_stuck = (
        status in STUCK_ELIGIBLE_TASK_STATUSES and pres["presence"] == "silent"
    )
    if is_stuck:
        mins = pres["silent_minutes"]
        reason = f"{mins}분째 신호 없음" if mins is not None else "신호 없음"
        return {
            "device_presence": pres["presence"],
            "device_silent": True,
            "device_silent_minutes": mins,
            "maybe_stuck": True,
            "stuck_reason": reason,
        }
    return {
        "device_presence": pres["presence"],
        "device_silent": False,
        "device_silent_minutes": None,
        "maybe_stuck": False,
        "stuck_reason": None,
    }


def _task_device_silent_info(
    status: str | None,
    assignee_id: str | None,
    device_last_seen_at: int | str | None,
    device_status: str | None,
    now: int,
) -> tuple[bool, int | None]:
    info = _task_device_presence_info(
        status, assignee_id, device_last_seen_at, device_status, now
    )
    return info["device_silent"], info["device_silent_minutes"]


def _env_minutes(name: str, default: int) -> int:
    raw = os.environ.get(name, "").strip()
    if not raw:
        return default
    try:
        val = int(raw)
        return val if val > 0 else default
    except ValueError:
        return default


def _task_no_progress_info(
    status: str | None,
    last_progress_at: int | str | None,
    updated_at: int | str | None,
    created_at: int | str | None,
    now: int,
    *,
    assignee_kind: str | None = None,
    assignee_person_id: str | None = None,
    warn_min: int | None = None,
) -> dict[str, Any]:
    if (
        _is_human_assignee_fields(assignee_kind, assignee_person_id)
        or status not in STUCK_ELIGIBLE_TASK_STATUSES
    ):
        return {
            "no_progress_minutes": None,
            "no_progress": False,
            "no_progress_reason": None,
        }
    anchor: int | None = None
    for candidate in (last_progress_at, updated_at, created_at):
        if candidate is not None and str(candidate).strip():
            val = int(candidate)
            if val > 0:
                anchor = val
                break
    if anchor is None:
        return {
            "no_progress_minutes": None,
            "no_progress": False,
            "no_progress_reason": None,
        }
    threshold_min = (
        warn_min
        if warn_min is not None
        else _env_minutes("TEAMD_NO_PROGRESS_WARN_MIN", DEFAULT_NO_PROGRESS_WARN_MIN)
    )
    elapsed_ms = max(0, now - anchor)
    mins = elapsed_ms // _PRESENCE_MIN_MS
    is_warn = mins >= threshold_min
    return {
        "no_progress_minutes": mins if is_warn else None,
        "no_progress": is_warn,
        "no_progress_reason": f"{mins}분째 소식 없음" if is_warn else None,
    }


def _enrich_task_row(row: sqlite3.Row, now: int | None = None) -> dict[str, Any]:
    d = dict(row)
    device_last_seen_at = d.pop("_assignee_device_last_seen_at", None)
    device_status = d.pop("_assignee_device_status", None)
    d["depends_on"] = _parse_json(d.get("depends_on"), [])
    d["start_at"] = d.get("start_at")
    d["sort_order"] = int(d.get("sort_order") or 0)
    d["version"] = int(d.get("version") or 1)
    raw_kind = (d.get("assignee_kind") or "agent").strip()
    raw_person = d.get("assignee_person_id")
    has_person = bool(isinstance(raw_person, str) and raw_person.strip())
    has_agent = bool(isinstance(d.get("assignee_id"), str) and d["assignee_id"].strip())
    if raw_kind == "human" or has_person:
        d["assignee_kind"] = "human"
    elif has_agent:
        d["assignee_kind"] = "agent"
    else:
        d["assignee_kind"] = None
    if "assignee_person_id" not in d:
        d["assignee_person_id"] = None
    if "assignee_person" not in d:
        if d["assignee_kind"] == "human":
            pid = (raw_person or "").strip()
            d["assignee_person"] = (
                OWNER_DISPLAY_NAME if pid == OWNER_PERSON_ID else (pid or None)
            )
        else:
            d["assignee_person"] = None
    current_ms = now_ms() if now is None else int(now)
    pres_info = _task_device_presence_info(
        d.get("status"),
        d.get("assignee_id"),
        device_last_seen_at,
        device_status,
        current_ms,
        assignee_kind=d.get("assignee_kind"),
        assignee_person_id=d.get("assignee_person_id"),
    )
    d["device_presence"] = pres_info["device_presence"]
    d["device_silent"] = pres_info["device_silent"]
    d["device_silent_minutes"] = pres_info["device_silent_minutes"]
    d["maybe_stuck"] = pres_info["maybe_stuck"]
    d["stuck_reason"] = pres_info["stuck_reason"]
    d.setdefault("last_progress_at", None)
    np_info = _task_no_progress_info(
        d.get("status"),
        d.get("last_progress_at"),
        d.get("updated_at"),
        d.get("created_at"),
        current_ms,
        assignee_kind=d.get("assignee_kind"),
        assignee_person_id=d.get("assignee_person_id"),
    )
    d["no_progress_minutes"] = np_info["no_progress_minutes"]
    d["no_progress"] = np_info["no_progress"]
    d["no_progress_reason"] = np_info["no_progress_reason"]
    return d


def _non_empty_trimmed(val: Any) -> str | None:
    if not isinstance(val, str):
        return None
    s = val.strip()
    return s if s else None


def _parse_expected_version(raw: Any) -> int | None:
    if raw is None:
        return None
    if isinstance(raw, bool):
        raise ValueError("expected_version must be an integer >= 1.")
    if isinstance(raw, int):
        val = raw
    elif isinstance(raw, str):
        s = raw.strip()
        if not s:
            return None
        try:
            val = int(s)
        except ValueError as exc:
            raise ValueError("expected_version must be an integer >= 1.") from exc
    else:
        raise ValueError("expected_version must be an integer >= 1.")
    if val < 1:
        raise ValueError("expected_version must be an integer >= 1.")
    return val


def _extract_block_reason_from_audit(event: str, detail: Any) -> str | None:
    parsed = _parse_json(detail, None)
    if not isinstance(parsed, dict) or parsed.get("to") != "blocked":
        return None
    reason = _non_empty_trimmed(parsed.get("close_reason")) or _non_empty_trimmed(
        parsed.get("reason")
    )
    if reason is not None:
        return reason
    if event == "attempts_exhausted":
        attempt = parsed.get("attempt")
        max_attempts = parsed.get("max_attempts")
        if isinstance(attempt, int) and isinstance(max_attempts, int):
            return (
                f"임대 만료로 최대 시도 횟수({attempt}/{max_attempts}회)에 도달해 차단되었습니다."
            )
    return None


def _table_exists(conn: sqlite3.Connection, table_name: str) -> bool:
    row = conn.execute(
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?",
        (table_name,),
    ).fetchone()
    return row is not None


def _load_block_reasons(
    conn: sqlite3.Connection, task_ids: list[str]
) -> dict[str, str]:
    """Resolve current block_reason strictly from current block audit or post-block non-auto records."""
    reasons: dict[str, str] = {}
    has_task_comments = _table_exists(conn, "task_comments")
    seen: set[str] = set()
    for task_id in task_ids:
        if not task_id or task_id in seen:
            continue
        seen.add(task_id)
        audit_rows = conn.execute(
            """
            SELECT event, at, detail
            FROM task_audit
            WHERE task_id = ?
              AND event IN ('transition', 'evidence_rejected', 'rework', 'evidence_blocked', 'attempts_exhausted')
            ORDER BY seq DESC
            """,
            (task_id,),
        ).fetchall()
        found: str | None = None
        blocked_at: int | None = None
        for row in audit_rows:
            parsed = _parse_json(row["detail"], None)
            if isinstance(parsed, dict) and parsed.get("to") == "blocked":
                blocked_at = int(row["at"]) if row["at"] is not None else None
                found = _extract_block_reason_from_audit(row["event"], row["detail"])
                break
        if found is None and has_task_comments:
            if blocked_at is not None:
                comment = conn.execute(
                    """
                    SELECT body FROM task_comments
                    WHERE task_id = ?
                      AND entry_kind = 'blocker'
                      AND created_at > ?
                    ORDER BY created_at DESC, comment_id DESC
                    LIMIT 1
                    """,
                    (task_id, blocked_at),
                ).fetchone()
            else:
                comment = conn.execute(
                    """
                    SELECT body FROM task_comments
                    WHERE task_id = ?
                      AND entry_kind = 'blocker'
                    ORDER BY created_at DESC, comment_id DESC
                    LIMIT 1
                    """,
                    (task_id,),
                ).fetchone()
            if comment is not None:
                found = _non_empty_trimmed(comment["body"])
        if found is None:
            if blocked_at is not None:
                thr = conn.execute(
                    """
                    SELECT tc.body AS body, th.title AS title
                    FROM threads th
                    LEFT JOIN thread_comments tc ON tc.thread_id = th.thread_id
                    WHERE th.task_id = ?
                      AND th.kind = 'blocker'
                      AND th.created_by != 'teamd'
                      AND th.status IN ('open', 'needs_human')
                      AND COALESCE(tc.created_at, th.created_at) > ?
                    ORDER BY COALESCE(tc.created_at, th.created_at) DESC, th.thread_id DESC
                    LIMIT 1
                    """,
                    (task_id, blocked_at),
                ).fetchone()
            else:
                thr = conn.execute(
                    """
                    SELECT tc.body AS body, th.title AS title
                    FROM threads th
                    LEFT JOIN thread_comments tc ON tc.thread_id = th.thread_id
                    WHERE th.task_id = ?
                      AND th.kind = 'blocker'
                      AND th.created_by != 'teamd'
                      AND th.status IN ('open', 'needs_human')
                    ORDER BY COALESCE(th.updated_at, th.created_at) DESC, th.thread_id DESC, tc.created_at ASC
                    LIMIT 1
                    """,
                    (task_id,),
                ).fetchone()
            if thr is not None:
                found = _non_empty_trimmed(thr["body"]) or _non_empty_trimmed(
                    thr["title"]
                )
        if found is not None:
            reasons[task_id] = found
    return reasons


def _attach_block_reasons(
    conn: sqlite3.Connection, tasks: list[dict[str, Any]]
) -> None:
    blocked_ids = [
        t["task_id"] for t in tasks if t.get("status") == "blocked" and t.get("task_id")
    ]
    reasons = _load_block_reasons(conn, blocked_ids) if blocked_ids else {}
    for task in tasks:
        if task.get("status") == "blocked":
            task["block_reason"] = reasons.get(task.get("task_id", ""))
        else:
            task["block_reason"] = None


def _format_blocked_subtitle(
    block_reason: str | None, assignee: str, attempt: int, reworks: int
) -> str:
    base = f"담당: {assignee} · attempt {attempt} · reworks {reworks}"
    reason = _non_empty_trimmed(block_reason)
    if reason is None:
        return base
    single_line = reason.splitlines()[0].strip() if reason.splitlines() else reason
    preview = (
        f"{single_line[:120]}…" if len(single_line) > 120 else single_line
    )
    return f"{preview} · {base}"


def _notify_cancelled_dependency_dependents(
    conn: sqlite3.Connection,
    cancelled_task_id: str,
    actor: str,
    reason: str | None,
    ts: int,
) -> list[str]:
    closed_placeholders = ",".join("?" for _ in CLOSED_TASK_STATUSES)
    rows = conn.execute(
        f"SELECT task_id, depends_on FROM tasks WHERE status NOT IN ({closed_placeholders})",
        tuple(CLOSED_TASK_STATUSES),
    ).fetchall()
    notified: list[str] = []
    for row in rows:
        dep_tid = row["task_id"]
        if dep_tid == cancelled_task_id:
            continue
        deps = _parse_json(row["depends_on"], [])
        if not isinstance(deps, list):
            continue
        if cancelled_task_id not in {
            d.strip() for d in deps if isinstance(d, str) and d.strip()
        }:
            continue
        detail = {
            "cancelled_task_id": cancelled_task_id,
            "reason": _non_empty_trimmed(reason),
        }
        conn.execute(
            """
            INSERT INTO task_audit (task_id, at, actor, event, detail)
            VALUES (?, ?, ?, 'dependency_cancelled', ?)
            """,
            (dep_tid, ts, actor, json.dumps(detail, ensure_ascii=False)),
        )
        notified.append(dep_tid)
    return notified


def _close_auto_blocker_threads(
    conn: sqlite3.Connection,
    task_id: str,
    actor: str,
    resolution: str,
    ts: int,
) -> None:
    thread_cols = {
        r["name"] for r in conn.execute("PRAGMA table_info(threads)").fetchall()
    }
    if "waiting_on" in thread_cols:
        conn.execute(
            """
            UPDATE threads
            SET status = 'resolved',
                resolution = ?,
                decided_by = ?,
                decided_at = ?,
                waiting_on = 'none',
                updated_at = ?
            WHERE task_id = ?
              AND kind = 'blocker'
              AND created_by = 'teamd'
              AND status IN ('open', 'needs_human')
            """,
            (resolution, actor, ts, ts, task_id),
        )
    else:
        conn.execute(
            """
            UPDATE threads
            SET status = 'resolved',
                resolution = ?,
                decided_by = ?,
                decided_at = ?,
                updated_at = ?
            WHERE task_id = ?
              AND kind = 'blocker'
              AND created_by = 'teamd'
              AND status IN ('open', 'needs_human')
            """,
            (resolution, actor, ts, ts, task_id),
        )


def _task_select_sql(conn: sqlite3.Connection, where_sql: str = "", order_sql: str = "") -> str:
    has_people = _table_exists(conn, "people")
    if has_people:
        dev_cols = {
            r["name"] for r in conn.execute("PRAGMA table_info(devices)").fetchall()
        }
        has_dev_person = "person_id" in dev_cols
        name_expr = (
            "CASE "
            f"WHEN t.assignee_kind = 'human' AND t.assignee_person_id = '{OWNER_PERSON_ID}' THEN '{OWNER_DISPLAY_NAME}' "
            "WHEN t.assignee_kind = 'human' AND t.assignee_person_id IS NOT NULL THEN COALESCE(hp.display_name, t.assignee_person_id) "
            "ELSE m.display_name "
            "END AS assignee_name"
        )
        person_else = "ap.display_name" if has_dev_person else "NULL"
        person_expr = (
            "CASE "
            f"WHEN t.assignee_kind = 'human' AND t.assignee_person_id = '{OWNER_PERSON_ID}' THEN '{OWNER_DISPLAY_NAME}' "
            "WHEN t.assignee_kind = 'human' AND t.assignee_person_id IS NOT NULL THEN COALESCE(hp.display_name, t.assignee_person_id) "
            f"ELSE {person_else} "
            "END AS assignee_person"
        )
        extra_joins = (
            "LEFT JOIN people hp ON hp.person_id = t.assignee_person_id\n        "
            + ("LEFT JOIN people ap ON ap.person_id = d.person_id" if has_dev_person else "")
        )
    else:
        name_expr = (
            "CASE "
            f"WHEN t.assignee_kind = 'human' AND t.assignee_person_id = '{OWNER_PERSON_ID}' THEN '{OWNER_DISPLAY_NAME}' "
            "WHEN t.assignee_kind = 'human' AND t.assignee_person_id IS NOT NULL THEN t.assignee_person_id "
            "ELSE m.display_name "
            "END AS assignee_name"
        )
        person_expr = (
            "CASE "
            f"WHEN t.assignee_kind = 'human' AND t.assignee_person_id = '{OWNER_PERSON_ID}' THEN '{OWNER_DISPLAY_NAME}' "
            "WHEN t.assignee_kind = 'human' AND t.assignee_person_id IS NOT NULL THEN t.assignee_person_id "
            "ELSE NULL "
            "END AS assignee_person"
        )
        extra_joins = ""

    is_human_sql = "(t.assignee_kind = 'human' OR (t.assignee_person_id IS NOT NULL AND t.assignee_person_id != ''))"
    return f"""
        SELECT
            t.*,
            a.name AS area_name,
            {name_expr},
            m.host_id AS assignee_host,
            CASE WHEN {is_human_sql} THEN NULL ELSE d.last_seen_at END AS _assignee_device_last_seen_at,
            CASE WHEN {is_human_sql} THEN NULL ELSE d.status END AS _assignee_device_status,
            {person_expr},
            ms.title AS milestone_title,
            (SELECT COUNT(*) FROM threads th WHERE th.task_id = t.task_id) AS thread_count
        FROM tasks t
        LEFT JOIN areas a ON a.area_id = t.area_id
        LEFT JOIN members m ON m.peer_id = t.assignee_id
        LEFT JOIN devices d ON d.host_id = m.host_id
        {extra_joins}
        LEFT JOIN milestones ms ON ms.milestone_id = t.milestone_id
        {where_sql}
        {order_sql}
    """


def list_tasks(
    conn: sqlite3.Connection,
    project_id: str | None = None,
    milestone_id: str | None = None,
    status: str | None = None,
    area_id: str | None = None,
    assignee_kind: str | None = None,
    assignee_person_id: str | None = None,
    assignee_id: str | None = None,
    now: int | None = None,
) -> list[dict[str, Any]]:
    clauses: list[str] = []
    params: list[Any] = []
    if project_id:
        clauses.append("t.project_id = ?")
        params.append(project_id)
    if milestone_id:
        clauses.append("t.milestone_id = ?")
        params.append(milestone_id)
    if area_id:
        clauses.append("t.area_id = ?")
        params.append(area_id)
    if assignee_kind is not None:
        kind = assignee_kind.strip()
        if kind:
            if kind == "human":
                clauses.append(
                    "(t.assignee_kind = 'human' OR (t.assignee_person_id IS NOT NULL AND t.assignee_person_id != ''))"
                )
            elif kind == "agent":
                clauses.append(
                    "(COALESCE(t.assignee_kind, 'agent') != 'human' AND t.assignee_id IS NOT NULL AND t.assignee_id != '')"
                )
            elif kind in ("none", "unassigned"):
                clauses.append(
                    "((t.assignee_id IS NULL OR t.assignee_id = '') "
                    "AND (t.assignee_person_id IS NULL OR t.assignee_person_id = '') "
                    "AND COALESCE(t.assignee_kind, 'agent') != 'human')"
                )
            else:
                raise ValueError(f"Invalid assignee_kind filter: {kind}")
    if assignee_person_id is not None:
        pid = assignee_person_id.strip()
        if pid:
            clauses.append("t.assignee_kind = 'human' AND t.assignee_person_id = ?")
            params.append(pid)
    if assignee_id is not None:
        aid = assignee_id.strip()
        if aid:
            clauses.append(
                "COALESCE(t.assignee_kind, 'agent') != 'human' AND t.assignee_id = ?"
            )
            params.append(aid)
    if status:
        statuses = [s.strip() for s in status.split(",") if s.strip()]
        if len(statuses) == 1:
            clauses.append("t.status = ?")
            params.append(statuses[0])
        elif statuses:
            placeholders = ",".join("?" for _ in statuses)
            clauses.append(f"t.status IN ({placeholders})")
            params.extend(statuses)

    where_sql = f"WHERE {' AND '.join(clauses)}" if clauses else ""
    sql = _task_select_sql(
        conn,
        where_sql=where_sql,
        order_sql="ORDER BY t.sort_order ASC, t.created_at ASC",
    )
    rows = conn.execute(sql, params).fetchall()
    current_ms = now_ms() if now is None else int(now)
    tasks = [_enrich_task_row(r, now=current_ms) for r in rows]
    _attach_block_reasons(conn, tasks)
    return tasks


def list_human_tasks(
    conn: sqlite3.Connection,
    person_id: str,
    project_id: str | None = None,
    status: str | None = None,
    now: int | None = None,
) -> list[dict[str, Any]]:
    """List tasks assigned to a human ('owner' or invited person_id)."""
    return list_tasks(
        conn,
        project_id=project_id,
        status=status,
        assignee_kind="human",
        assignee_person_id=person_id,
        now=now,
    )


def require_assignee_for_running(
    conn: sqlite3.Connection,
    task_id: str,
    incoming_assignee_id: str | None = None,
    incoming_assignee_person_id: str | None = None,
) -> None:
    """Raise ValueError when transitioning an unassigned task to running."""
    if _non_empty_trimmed(incoming_assignee_id) or _non_empty_trimmed(
        incoming_assignee_person_id
    ):
        return
    row = conn.execute(
        "SELECT assignee_id, assignee_kind, assignee_person_id FROM tasks WHERE task_id = ?",
        (task_id,),
    ).fetchone()
    if row is None:
        raise LookupError(f"Task not found: {task_id}")
    has_agent = bool(_non_empty_trimmed(row["assignee_id"]))
    has_human = (
        (row["assignee_kind"] or "").strip() == "human"
        and bool(_non_empty_trimmed(row["assignee_person_id"]))
    )
    if has_agent or has_human:
        return
    raise ValueError(
        "누가 할지 먼저 정해 주세요. 담당자를 지정한 뒤 '하는 중'으로 옮길 수 있습니다."
    )


def assign_task_to_human(
    conn: sqlite3.Connection,
    task_id: str,
    person_id: str,
    actor: str = "human",
    expected_version: int | None = None,
) -> dict[str, Any]:
    """Assign a task directly to a human with CAS expected_version support.

    Clears agent-only assignee_id, lease_until, and broker_msg_id and increments version.
    """
    parsed_expected_version = _parse_expected_version(expected_version)
    with transaction(conn):
        existing = conn.execute(
            """
            SELECT project_id, status, assignee_id, assignee_kind, assignee_person_id, version
            FROM tasks WHERE task_id = ?
            """,
            (task_id,),
        ).fetchone()
        if existing is None:
            raise LookupError(f"Task not found: {task_id}")
        cur_status = existing["status"]
        if cur_status in CLOSED_TASK_STATUSES:
            raise ConflictError(
                f"Cannot assign closed task {task_id} (status '{cur_status}')."
            )
        current_version = int(existing["version"] or 1)
        cas_version = (
            parsed_expected_version
            if parsed_expected_version is not None
            else current_version
        )
        if current_version != cas_version:
            raise ConflictError(
                f"Task was updated concurrently (expected version {cas_version}, "
                f"current {current_version}); please re-read and retry."
            )
        valid_person_id = validate_human_person_id(
            conn, person_id, existing["project_id"]
        )
        ts = now_ms()
        actor_clean = (actor or "human").strip() or "human"
        cur = conn.execute(
            """
            UPDATE tasks
            SET assignee_kind = 'human',
                assignee_person_id = ?,
                assignee_id = NULL,
                lease_until = NULL,
                broker_msg_id = NULL,
                updated_at = ?,
                version = version + 1
            WHERE task_id = ? AND version = ?
            """,
            (valid_person_id, ts, task_id, cas_version),
        )
        if cur.rowcount != 1:
            raise ConflictError(
                f"Task was updated concurrently (expected version {cas_version}); "
                "please re-read and retry."
            )
        conn.execute(
            """
            INSERT INTO task_audit (task_id, at, actor, event, detail)
            VALUES (?, ?, ?, 'assigned_human', ?)
            """,
            (
                task_id,
                ts,
                actor_clean,
                json.dumps(
                    {
                        "from_assignee_kind": existing["assignee_kind"],
                        "from_assignee_id": existing["assignee_id"],
                        "from_assignee_person_id": existing["assignee_person_id"],
                        "assignee_kind": "human",
                        "assignee_person_id": valid_person_id,
                    },
                    ensure_ascii=False,
                ),
            ),
        )

    updated = get_task(conn, task_id)
    assert updated is not None
    return updated


def get_task(
    conn: sqlite3.Connection, task_id: str, now: int | None = None
) -> dict[str, Any] | None:
    sql = _task_select_sql(conn, where_sql="WHERE t.task_id = ?")
    row = conn.execute(sql, (task_id,)).fetchone()
    if row is None:
        return None
    task = _enrich_task_row(row, now=now)
    _attach_block_reasons(conn, [task])
    return task


_ASCII_LOWER_TRANS = str.maketrans(
    "ABCDEFGHIJKLMNOPQRSTUVWXYZ", "abcdefghijklmnopqrstuvwxyz"
)


def _ascii_lower(value: str) -> str:
    return value.translate(_ASCII_LOWER_TRANS)


def _task_row_visible_for_dep(
    allowed_projects: set[str] | frozenset[str] | None,
    person_id: str | None,
    project_id: str,
    proposed_by_person_id: str | None,
    approved_at: int | None,
) -> bool:
    if allowed_projects is None:
        return True
    if project_id not in allowed_projects:
        return False
    is_unapproved = (
        bool(proposed_by_person_id and str(proposed_by_person_id).strip())
        and approved_at is None
    )
    if is_unapproved:
        return person_id is not None and proposed_by_person_id == person_id
    return True


def _escape_sql_like(value: str) -> str:
    return value.replace("\\", "\\\\").replace("%", "\\%").replace("_", "\\_")


def _resolve_dependency_task_id(
    conn: sqlite3.Connection,
    raw_entry: str,
    allowed_projects: set[str] | frozenset[str] | None = None,
    person_id: str | None = None,
) -> str:
    # 1. Exact canonical task_id match first.
    exact = conn.execute(
        """
        SELECT task_id, project_id, proposed_by_person_id, approved_at
        FROM tasks
        WHERE task_id = ?
        """,
        (raw_entry,),
    ).fetchone()
    if exact is not None:
        if _task_row_visible_for_dep(
            allowed_projects,
            person_id,
            exact["project_id"] or "",
            exact["proposed_by_person_id"],
            exact["approved_at"],
        ):
            return str(exact["task_id"])
        # Fail identically to a missing task so non-visible IDs are not leaked.
        raise ValueError(f"Unknown depends_on task_id: {raw_entry}")

    # 2. Short ID / suffix match (optional single leading '#').
    suffix = raw_entry[1:] if raw_entry.startswith("#") else raw_entry
    if not suffix or any(ch.isspace() for ch in suffix):
        raise ValueError(f"Unknown depends_on task_id: {raw_entry}")
    if len(suffix) < MIN_DEPENDS_ON_SUFFIX_LEN:
        raise ValueError(
            f"Unknown depends_on task_id: {raw_entry} "
            f"(short ID suffix must be at least {MIN_DEPENDS_ON_SUFFIX_LEN} characters)."
        )

    suffix_lower = _ascii_lower(suffix)
    like_pattern = f"%{_escape_sql_like(suffix)}"
    candidates = conn.execute(
        """
        SELECT task_id, project_id, proposed_by_person_id, approved_at
        FROM tasks
        WHERE task_id LIKE ? ESCAPE '\\'
        ORDER BY task_id ASC
        """,
        (like_pattern,),
    ).fetchall()

    matches: list[str] = []
    for row in candidates:
        tid = row["task_id"]
        if not tid:
            continue
        if not _ascii_lower(str(tid)).endswith(suffix_lower):
            continue
        if _task_row_visible_for_dep(
            allowed_projects,
            person_id,
            row["project_id"] or "",
            row["proposed_by_person_id"],
            row["approved_at"],
        ):
            matches.append(str(tid))

    if len(matches) == 1:
        return matches[0]
    if len(matches) == 0:
        raise ValueError(f"Unknown depends_on task_id: {raw_entry}")
    raise ValueError(
        f"Ambiguous depends_on task_id '{raw_entry}': matches {len(matches)} tasks; "
        "use the full task_id."
    )


def _find_dependency_cycle(
    conn: sqlite3.Connection,
    start_task_id: str,
    dep_id: str,
) -> list[str] | None:
    visited: set[str] = set()
    stack: list[tuple[str, list[str]]] = [(dep_id, [start_task_id, dep_id])]
    while stack:
        cur_id, path = stack.pop()
        if cur_id in visited:
            continue
        visited.add(cur_id)
        row = conn.execute(
            "SELECT depends_on FROM tasks WHERE task_id = ?",
            (cur_id,),
        ).fetchone()
        if row is None:
            continue
        deps = _parse_json(row["depends_on"], [])
        if not isinstance(deps, list):
            continue
        for item in deps:
            if not isinstance(item, str):
                continue
            nxt = item.strip()
            if not nxt:
                continue
            if nxt == start_task_id:
                return [*path, start_task_id]
            if nxt not in visited:
                stack.append((nxt, [*path, nxt]))
    return None


MIN_DEPENDS_ON_SUFFIX_LEN = 4


def validate_and_resolve_depends_on(
    conn: sqlite3.Connection,
    task_id: str,
    raw_depends_on: Any,
    allowed_projects: set[str] | frozenset[str] | None = None,
    person_id: str | None = None,
    existing_depends_on: list[str] | set[str] | frozenset[str] | None = None,
) -> list[str]:
    """Resolve and validate a ``depends_on`` list against existing tasks.

    - Rejects non-list inputs and non-string entries with ``ValueError``.
    - Preserves unchanged entries from ``existing_depends_on`` so legacy invalid
      or cyclic rows can be re-saved or pruned without failing validation.
    - For newly added entries, resolves exact canonical ``task_id`` first;
      otherwise resolves a short ID (optional single leading ``#``, e.g.
      ``#8666``, at least 4 characters after any ``#``) matching exactly one
      visible existing task ID as a suffix (ASCII case-insensitive, SQL ``LIKE``
      wildcards escaped). Fails closed on 0 or >1 matches.
    - When ``allowed_projects`` is not ``None``, enforces visibility scope
      (``project_id`` in ``allowed_projects``, and unapproved proposals visible
      only to ``person_id``) before counting matches and before returning error
      messages to prevent existence or ambiguity-oracle leaks.
    - Rejects self-dependencies and reachable cycles (DFS with ``visited`` set
      so legacy cycles never hang). Omits hidden intermediate IDs when
      ``allowed_projects`` is set.
    - Deduplicates resolved canonical IDs while preserving input order.
    """
    if not isinstance(raw_depends_on, list):
        raise ValueError("depends_on must be a list of task IDs.")

    existing_set: set[str] = set()
    if existing_depends_on:
        for existing_item in existing_depends_on:
            if isinstance(existing_item, str):
                ex_trimmed = existing_item.strip()
                if ex_trimmed:
                    existing_set.add(ex_trimmed)

    resolved: list[str] = []
    seen: set[str] = set()
    for item in raw_depends_on:
        if not isinstance(item, str):
            raise ValueError("depends_on entries must be task ID strings.")
        trimmed = item.strip()
        if not trimmed:
            continue
        if trimmed in existing_set:
            if trimmed not in seen:
                seen.add(trimmed)
                resolved.append(trimmed)
            continue
        canonical = _resolve_dependency_task_id(
            conn, trimmed, allowed_projects=allowed_projects, person_id=person_id
        )
        if canonical == task_id:
            raise ValueError(f"Task '{task_id}' cannot depend on itself.")
        cycle = _find_dependency_cycle(conn, task_id, canonical)
        if cycle is not None:
            if allowed_projects is not None:
                raise ValueError(
                    f"Cyclic depends_on detected: '{task_id}' -> '{canonical}' "
                    "creates a dependency cycle."
                )
            raise ValueError(f"Cyclic depends_on detected: {' -> '.join(cycle)}.")
        if canonical not in seen:
            seen.add(canonical)
            resolved.append(canonical)
    return resolved


def create_task(conn: sqlite3.Connection, data: dict[str, Any]) -> dict[str, Any]:
    title = (data.get("title") or "").strip()
    if not title:
        raise ValueError("Task title is required.")

    project_id = _non_empty_trimmed(data.get("project_id"))
    area_ref = (data.get("area_id") or "").strip()
    if not area_ref:
        target_project_id = project_id or _default_project_id(conn)
        if not target_project_id:
            raise ValueError("area_id is required when no project_id is available.")
        with transaction(conn):
            area = _ensure_default_all_area(conn, target_project_id)
        project_id = target_project_id
    else:
        area = _resolve_area_row(conn, area_ref, project_id=project_id)
        if area is None:
            raise ValueError(f"Unknown area: {area_ref}")
        if area["approved_by"] is None:
            raise ValueError(
                f"Area '{area['name']}' is not approved yet (approved_by IS NULL)."
            )
        project_id = project_id or area["project_id"]
        if project_id != area["project_id"]:
            raise ValueError("area_id does not belong to the specified project_id.")

    priority = data.get("priority") or "P1"
    if priority not in VALID_PRIORITIES:
        raise ValueError(f"Invalid priority: {priority}")

    status = data.get("status") or "queued"
    if status not in VALID_TASK_STATUSES:
        raise ValueError(f"Invalid task status: {status}")

    task_id = data.get("task_id") or new_id("T-")

    raw_depends_on = data.get("depends_on")
    if raw_depends_on is None:
        depends_on: list[str] = []
    else:
        depends_on = validate_and_resolve_depends_on(conn, task_id, raw_depends_on)

    start_at = _parse_optional_int(data.get("start_at"), "start_at")
    due_at = _parse_optional_int(data.get("due_at"), "due_at")
    _validate_date_range(start_at, due_at)
    sort_order = _parse_sort_order(data.get("sort_order"), default=0)

    parent_task_id = data.get("parent_task_id") or None
    if parent_task_id == task_id:
        raise ValueError("parent_task_id cannot reference the task itself.")
    ts = now_ms()
    created_by = data.get("created_by") or "human"
    branch = data.get("branch")
    if branch is None:
        branch = area["branch"] if area["branch_mode"] == "direct" else f"task/{task_id}"

    raw_assignee_id = _non_empty_trimmed(data.get("assignee_id"))
    raw_assignee_kind = _non_empty_trimmed(data.get("assignee_kind"))
    raw_assignee_person_id = _non_empty_trimmed(data.get("assignee_person_id"))
    if raw_assignee_kind is not None and raw_assignee_kind not in VALID_ASSIGNEE_KINDS:
        raise ValueError(
            f"Invalid assignee_kind: {raw_assignee_kind} (expected 'agent' or 'human')."
        )
    if raw_assignee_kind == "human" or raw_assignee_person_id is not None:
        if raw_assignee_id is not None:
            raise ValueError(
                "에이전트 담당자(assignee_id)와 사람 담당자(assignee_person_id)를 동시에 지정할 수 없습니다."
            )
        if raw_assignee_kind == "agent":
            raise ValueError(
                "assignee_kind='agent'일 때는 assignee_person_id를 지정할 수 없습니다."
            )
        if raw_assignee_person_id is None:
            raise ValueError("사람 담당자(assignee_person_id)를 선택해 주세요.")
        assignee_id = None
        assignee_kind = "human"
        assignee_person_id = validate_human_person_id(
            conn, raw_assignee_person_id, project_id
        )
    else:
        assignee_id = raw_assignee_id
        assignee_kind = "agent"
        assignee_person_id = None

    raw_fork_id = _non_empty_trimmed(data.get("fork_id"))
    raw_host_id = _non_empty_trimmed(data.get("host_id"))
    fork_id_host = (
        _non_empty_trimmed(data.get("fork_id_host")) or raw_host_id
        if raw_fork_id is not None
        else None
    )
    fork_id_at = ts if raw_fork_id is not None else None
    norm_target_head = is_meaningful_target_head(data.get("target_head"))
    if norm_target_head is not None:
        raw_is_human = data.get("is_human")
        is_human_creator = (
            raw_is_human
            if isinstance(raw_is_human, bool)
            else _is_human_actor(created_by)
        )
        target_head_source: str | None = "human" if is_human_creator else "agent"
        target_head_host: str | None = (
            _non_empty_trimmed(data.get("target_head_host")) or raw_host_id
        )
        target_head_at: int | None = ts
        target_head_stage: str | None = "work"
    else:
        target_head_source = None
        target_head_host = None
        target_head_at = None
        target_head_stage = None

    with transaction(conn):
        conn.execute(
            """
            INSERT INTO tasks (
                task_id, project_id, milestone_id, area_id, parent_task_id,
                title, priority, start_at, due_at, depends_on, sort_order,
                assignee_id, assignee_kind, assignee_person_id, verifier_id,
                status, attempt, broker_msg_id, fork_id, fork_id_host, fork_id_at,
                target_head, target_head_source, target_head_host, target_head_at,
                target_head_stage,
                branch, pr_number, merge_sha, lease_until, last_heartbeat, last_progress_at, reworks,
                close_reason, created_by, created_at, updated_at
            ) VALUES (
                ?, ?, ?, ?, ?,
                ?, ?, ?, ?, ?, ?,
                ?, ?, ?, ?,
                ?, ?, ?, ?, ?, ?,
                ?, ?, ?, ?, ?,
                ?, ?, ?, ?, ?, ?, ?,
                ?, ?, ?, ?
            )
            """,
            (
                task_id,
                project_id,
                data.get("milestone_id"),
                area["area_id"],
                parent_task_id,
                title,
                priority,
                start_at,
                due_at,
                json.dumps(depends_on, ensure_ascii=False),
                sort_order,
                assignee_id,
                assignee_kind,
                assignee_person_id,
                data.get("verifier_id"),
                status,
                int(data.get("attempt") or 0),
                data.get("broker_msg_id"),
                raw_fork_id,
                fork_id_host,
                fork_id_at,
                norm_target_head,
                target_head_source,
                target_head_host,
                target_head_at,
                target_head_stage,
                branch,
                data.get("pr_number"),
                data.get("merge_sha"),
                data.get("lease_until"),
                data.get("last_heartbeat"),
                ts,
                int(data.get("reworks") or 0),
                data.get("close_reason"),
                created_by,
                ts,
                ts,
            ),
        )
        conn.execute(
            """
            INSERT INTO task_audit (task_id, at, actor, event, detail)
            VALUES (?, ?, ?, ?, ?)
            """,
            (
                task_id,
                ts,
                created_by,
                "created",
                json.dumps(
                    {
                        "title": title,
                        "area_id": area["area_id"],
                        "milestone_id": data.get("milestone_id"),
                        "priority": priority,
                        "status": status,
                    },
                    ensure_ascii=False,
                ),
            ),
        )

    created = get_task(conn, task_id)
    assert created is not None
    return created


def update_task(
    conn: sqlite3.Connection,
    task_id: str,
    data: dict[str, Any],
    actor: str = "human",
    *,
    is_human: bool | None = None,
    host_id: str | None = None,
) -> dict[str, Any]:
    expected_version = _parse_expected_version(data.get("expected_version"))
    resolved_is_human = (
        is_human
        if isinstance(is_human, bool)
        else (
            data.get("is_human")
            if isinstance(data.get("is_human"), bool)
            else _is_human_actor(actor)
        )
    )
    resolved_host_id = _non_empty_trimmed(host_id) or _non_empty_trimmed(data.get("host_id"))
    with transaction(conn):
        existing = conn.execute(
            "SELECT * FROM tasks WHERE task_id = ?", (task_id,)
        ).fetchone()
        if existing is None:
            raise LookupError(f"Task not found: {task_id}")
        current_version = int(existing["version"] or 1)
        if expected_version is not None and current_version != expected_version:
            raise ConflictError(
                f"Task was updated concurrently (expected version {expected_version}, "
                f"current {current_version}); please re-read and retry."
            )

        updates: dict[str, Any] = {}
        changes: dict[str, dict[str, Any]] = {}
        ts = now_ms()
        target_head_audit: dict[str, Any] | None = None
        cleared_fork = False
        agent_reassigned = False


        if "title" in data:
            title = (data.get("title") or "").strip()
            if not title:
                raise ValueError("Task title cannot be empty.")
            updates["title"] = title
            if title != existing["title"]:
                changes["title"] = {"from": existing["title"], "to": title}

        if "milestone_id" in data:
            raw_ms = data.get("milestone_id")
            if raw_ms is None or raw_ms == "":
                ms_id = None
            else:
                ms_id = str(raw_ms).strip()
                ms_row = conn.execute(
                    "SELECT project_id FROM milestones WHERE milestone_id = ?", (ms_id,)
                ).fetchone()
                if ms_row is None:
                    raise ValueError(f"Unknown milestone_id: {ms_id}")
                if ms_row["project_id"] != existing["project_id"]:
                    raise ValueError("milestone_id does not belong to the task's project.")
            updates["milestone_id"] = ms_id
            if ms_id != existing["milestone_id"]:
                changes["milestone_id"] = {"from": existing["milestone_id"], "to": ms_id}

        if "parent_task_id" in data:
            raw_parent = data.get("parent_task_id")
            if raw_parent is None or raw_parent == "":
                parent_id = None
            else:
                parent_id = str(raw_parent).strip()
                if parent_id == task_id:
                    raise ValueError("parent_task_id cannot reference the task itself.")
                cur: str | None = parent_id
                visited = {task_id}
                while cur is not None:
                    if cur in visited:
                        raise ValueError("Cyclic parent_task_id relationship is not allowed.")
                    visited.add(cur)
                    p_row = conn.execute(
                        "SELECT parent_task_id, project_id FROM tasks WHERE task_id = ?",
                        (cur,),
                    ).fetchone()
                    if p_row is None:
                        if cur == parent_id:
                            raise ValueError(f"Unknown parent_task_id: {parent_id}")
                        break
                    if cur == parent_id and p_row["project_id"] != existing["project_id"]:
                        raise ValueError("parent_task_id must belong to the same project.")
                    cur = p_row["parent_task_id"]
            updates["parent_task_id"] = parent_id
            if parent_id != existing["parent_task_id"]:
                changes["parent_task_id"] = {
                    "from": existing["parent_task_id"],
                    "to": parent_id,
                }

        if "area_id" in data:
            area_ref = (data.get("area_id") or "").strip()
            if not area_ref:
                raise ValueError("area_id cannot be empty.")
            area = _resolve_area_row(conn, area_ref, project_id=existing["project_id"])
            if area is None:
                raise ValueError(f"Unknown area: {area_ref}")
            if area["approved_by"] is None:
                raise ValueError(
                    f"Area '{area['name']}' is not approved yet (approved_by IS NULL)."
                )
            if area["project_id"] != existing["project_id"]:
                raise ValueError("area_id does not belong to the task's project.")
            updates["area_id"] = area["area_id"]
            if area["area_id"] != existing["area_id"]:
                changes["area_id"] = {"from": existing["area_id"], "to": area["area_id"]}

        if (
            "assignee_id" in data
            or "assignee_kind" in data
            or "assignee_person_id" in data
        ):
            old_assignee = existing["assignee_id"]
            old_kind = (existing["assignee_kind"] or "agent").strip()
            old_person = existing["assignee_person_id"]

            has_kind = "assignee_kind" in data
            has_person = "assignee_person_id" in data
            has_agent = "assignee_id" in data

            req_kind_raw: str | None = None
            if has_kind:
                raw_k = data.get("assignee_kind")
                req_kind_raw = "" if raw_k is None else str(raw_k).strip()
                if req_kind_raw and req_kind_raw not in VALID_ASSIGNEE_KINDS:
                    raise ValueError(
                        f"Invalid assignee_kind: {req_kind_raw} (expected 'agent' or 'human')."
                    )

            req_agent_present = False
            req_agent_val: str | None = None
            if has_agent:
                req_agent_present = True
                raw_a = data.get("assignee_id")
                s_a = "" if raw_a is None else str(raw_a).strip()
                req_agent_val = s_a or None

            req_person_present = False
            req_person_val: str | None = None
            if has_person:
                req_person_present = True
                raw_p = data.get("assignee_person_id")
                s_p = "" if raw_p is None else str(raw_p).strip()
                req_person_val = s_p or None

            if req_agent_val is not None and req_person_val is not None:
                raise ValueError(
                    "에이전트 담당자(assignee_id)와 사람 담당자(assignee_person_id)를 동시에 지정할 수 없습니다."
                )
            if req_kind_raw == "human" and req_agent_val is not None:
                raise ValueError(
                    "assignee_kind='human'일 때는 assignee_id를 지정할 수 없습니다."
                )
            if req_kind_raw == "agent" and req_person_val is not None:
                raise ValueError(
                    "assignee_kind='agent'일 때는 assignee_person_id를 지정할 수 없습니다."
                )

            clear_agent_lease = False
            if req_kind_raw == "human" or req_person_val is not None:
                if req_person_present:
                    if req_person_val is None:
                        raise ValueError(
                            "사람 담당자(assignee_person_id)를 선택해 주세요."
                        )
                    target_person = req_person_val
                else:
                    if not old_person:
                        raise ValueError(
                            "사람 담당자(assignee_person_id)를 선택해 주세요."
                        )
                    target_person = old_person
                valid_person = validate_human_person_id(
                    conn, target_person, existing["project_id"]
                )
                new_assignee = None
                new_kind = "human"
                new_person: str | None = valid_person
                clear_agent_lease = True
            elif req_agent_val is not None:
                mem = conn.execute(
                    "SELECT 1 FROM members WHERE peer_id = ?", (req_agent_val,)
                ).fetchone()
                if mem is None:
                    raise ValueError(f"Unknown assignee_id: {req_agent_val}")
                new_assignee = req_agent_val
                new_kind = "agent"
                new_person = None
            elif (
                req_kind_raw == ""
                or (req_agent_present and req_agent_val is None)
                or (req_person_present and req_person_val is None)
            ):
                new_assignee = None
                new_kind = "agent"
                new_person = None
                clear_agent_lease = old_kind == "human"
            else:
                new_assignee = old_assignee
                new_kind = "agent"
                new_person = None

            updates["assignee_id"] = new_assignee
            updates["assignee_kind"] = new_kind
            updates["assignee_person_id"] = new_person
            if clear_agent_lease:
                updates["lease_until"] = None
                updates["broker_msg_id"] = None
            if new_assignee != old_assignee:
                changes["assignee_id"] = {"from": old_assignee, "to": new_assignee}
                if old_assignee is not None:
                    agent_reassigned = True
            if new_kind != old_kind:
                changes["assignee_kind"] = {"from": old_kind, "to": new_kind}
            if new_person != old_person:
                changes["assignee_person_id"] = {"from": old_person, "to": new_person}

        if "priority" in data:
            priority = data.get("priority")
            if priority not in VALID_PRIORITIES:
                raise ValueError(f"Invalid priority: {priority}")
            updates["priority"] = priority
            if priority != existing["priority"]:
                changes["priority"] = {"from": existing["priority"], "to": priority}

        eff_start = existing["start_at"]
        eff_due = existing["due_at"]
        if "start_at" in data:
            eff_start = _parse_optional_int(data.get("start_at"), "start_at")
            updates["start_at"] = eff_start
            if eff_start != existing["start_at"]:
                changes["start_at"] = {"from": existing["start_at"], "to": eff_start}
        if "due_at" in data:
            eff_due = _parse_optional_int(data.get("due_at"), "due_at")
            updates["due_at"] = eff_due
            if eff_due != existing["due_at"]:
                changes["due_at"] = {"from": existing["due_at"], "to": eff_due}
        _validate_date_range(eff_start, eff_due)

        if "depends_on" in data:
            old_deps = _parse_json(existing["depends_on"], [])
            deps = validate_and_resolve_depends_on(
                conn,
                task_id,
                data.get("depends_on"),
                existing_depends_on=old_deps if isinstance(old_deps, list) else None,
            )
            updates["depends_on"] = json.dumps(deps, ensure_ascii=False)
            if deps != old_deps:
                changes["depends_on"] = {"from": old_deps, "to": deps}

        if "sort_order" in data:
            raw_sort = data.get("sort_order")
            if raw_sort is None or raw_sort == "":
                raise ValueError("sort_order must be an integer.")
            sort_order = _parse_sort_order(raw_sort)
            updates["sort_order"] = sort_order
            old_sort = int(existing["sort_order"] or 0)
            if sort_order != old_sort:
                changes["sort_order"] = {"from": old_sort, "to": sort_order}

        eff_head = existing["target_head"]
        eff_head_source = existing["target_head_source"]
        eff_head_host = existing["target_head_host"]
        eff_head_at = existing["target_head_at"]
        eff_head_stage = existing["target_head_stage"]

        if "fork_id" in data:
            new_fork = _non_empty_trimmed(data.get("fork_id"))
            old_fork = existing["fork_id"]
            if new_fork is None:
                if old_fork is not None:
                    (
                        updates["fork_id"],
                        updates["fork_id_host"],
                        updates["fork_id_at"],
                        eff_head,
                        eff_head_source,
                        eff_head_host,
                        eff_head_at,
                        eff_head_stage,
                    ) = _cleared_link_fields(
                        eff_head,
                        eff_head_source,
                        eff_head_host,
                        eff_head_at,
                        eff_head_stage,
                    )
                    updates["target_head"] = eff_head
                    updates["target_head_source"] = eff_head_source
                    updates["target_head_host"] = eff_head_host
                    updates["target_head_at"] = eff_head_at
                    updates["target_head_stage"] = eff_head_stage
                    changes["fork_id"] = {"from": old_fork, "to": None}
                    cleared_fork = True
            elif new_fork != old_fork:
                updates["fork_id"] = new_fork
                updates["fork_id_host"] = resolved_host_id
                updates["fork_id_at"] = ts
                changes["fork_id"] = {"from": old_fork, "to": new_fork}
        elif agent_reassigned and existing["fork_id"] is not None:
            (
                updates["fork_id"],
                updates["fork_id_host"],
                updates["fork_id_at"],
                eff_head,
                eff_head_source,
                eff_head_host,
                eff_head_at,
                eff_head_stage,
            ) = _cleared_link_fields(
                eff_head,
                eff_head_source,
                eff_head_host,
                eff_head_at,
                eff_head_stage,
            )
            updates["target_head"] = eff_head
            updates["target_head_source"] = eff_head_source
            updates["target_head_host"] = eff_head_host
            updates["target_head_at"] = eff_head_at
            updates["target_head_stage"] = eff_head_stage
            changes["fork_id"] = {"from": existing["fork_id"], "to": None}
            cleared_fork = True

        target_head_changed = False
        if "target_head" in data:
            next_head, next_source, next_host, next_at, next_stage, target_head_audit = (
                resolve_target_head_update(
                    existing_head=eff_head,
                    existing_source=eff_head_source,
                    existing_host=eff_head_host,
                    existing_at=eff_head_at,
                    existing_stage=eff_head_stage,
                    existing_status=existing["status"],
                    target_status=existing["status"],
                    incoming_target_head=data.get("target_head"),
                    is_human=resolved_is_human,
                    host_id=resolved_host_id,
                    ts=ts,
                    allow_human_clear=True,
                )
            )
            if (
                next_head != eff_head
                or next_source != eff_head_source
                or next_host != eff_head_host
                or next_at != eff_head_at
                or next_stage != eff_head_stage
            ):
                updates["target_head"] = next_head
                updates["target_head_source"] = next_source
                updates["target_head_host"] = next_host
                updates["target_head_at"] = next_at
                updates["target_head_stage"] = next_stage
                target_head_changed = True

        if changes or target_head_changed or target_head_audit is not None or cleared_fork:
            if target_head_changed or target_head_audit is not None:
                updates["last_progress_at"] = ts
            actor_clean = (actor or "human").strip() or "human"
            set_clauses = [f"{col} = ?" for col in updates]
            set_clauses.append("updated_at = ?")
            set_clauses.append("version = version + 1")
            params = list(updates.values()) + [ts, task_id]

            conn.execute(
                f"UPDATE tasks SET {', '.join(set_clauses)} WHERE task_id = ?",
                params,
            )
            if changes:
                schedule_fields = {
                    "start_at",
                    "due_at",
                    "sort_order",
                    "parent_task_id",
                    "depends_on",
                    "milestone_id",
                }
                event_name = (
                    "schedule_updated"
                    if any(k in schedule_fields for k in changes)
                    else "updated"
                )
                conn.execute(
                    """
                    INSERT INTO task_audit (task_id, at, actor, event, detail)
                    VALUES (?, ?, ?, ?, ?)
                    """,
                    (
                        task_id,
                        ts,
                        actor_clean,
                        event_name,
                        json.dumps({"changes": changes}, ensure_ascii=False),
                    ),
                )
            if target_head_audit is not None:
                conn.execute(
                    """
                    INSERT INTO task_audit (task_id, at, actor, event, detail)
                    VALUES (?, ?, ?, 'target_head_updated', ?)
                    """,
                    (
                        task_id,
                        ts,
                        actor_clean,
                        json.dumps(target_head_audit, ensure_ascii=False),
                    ),
                )

    updated = get_task(conn, task_id)
    assert updated is not None
    return updated


def lease_after_status_change(
    old_status: str, new_status: str, lease_until: int | None, now: int
) -> int | None:
    """Return the lease a task should carry after moving to ``new_status``.

    A lease belongs to the status it was issued for. Carrying it over would let the
    watchdog requeue a task that a human or a rework verdict has just restarted.
    Tasks without a lease (never picked up by an agent) stay without one.
    """
    # Imported here because state_machine imports this module at load time.
    from .state_machine import compute_lease_until

    if lease_until is None or old_status == new_status:
        return lease_until
    return compute_lease_until(new_status, now)


def transition_task(
    conn: sqlite3.Connection,
    task_id: str,
    new_status: str,
    actor: str = "human",
    close_reason: str | None = None,
    assignee_id: str | None = None,
    priority: str | None = None,
    expected_version: int | None = None,
    target_head: str | None = None,
    is_human: bool | None = None,
    host_id: str | None = None,
) -> dict[str, Any]:
    if new_status not in VALID_TASK_STATUSES:
        raise ValueError(f"Invalid task status: {new_status}")
    if priority is not None and priority not in VALID_PRIORITIES:
        raise ValueError(f"Invalid priority: {priority}")
    parsed_expected_version = _parse_expected_version(expected_version)

    auto_thread_id: str | None = None

    with transaction(conn):
        existing = conn.execute(
            "SELECT * FROM tasks WHERE task_id = ?", (task_id,)
        ).fetchone()
        if existing is None:
            raise LookupError(f"Task not found: {task_id}")
        current_version = int(existing["version"] or 1)
        if (
            parsed_expected_version is not None
            and current_version != parsed_expected_version
        ):
            raise ConflictError(
                f"Task was updated concurrently (expected version {parsed_expected_version}, "
                f"current {current_version}); please re-read and retry."
            )

        old_status = existing["status"]
        existing_is_human = is_human_assignee(existing)
        incoming_assignee = _non_empty_trimmed(assignee_id)
        if (
            incoming_assignee is not None
            and existing_is_human
            and not _is_human_actor(actor)
        ):
            check_not_human_assigned(conn, task_id)

        ts = now_ms()
        new_attempt = existing["attempt"] + (1 if new_status == "requeued" else 0)
        effective_close_reason = (
            close_reason
            if new_status in ("cancelled", "human_closed")
            else existing["close_reason"]
        )
        clears_agent_assignee = (
            new_status in ("queued", "requeued")
            and old_status
            in ("dispatched", "accepted", "running", "verifying", "verified")
            and incoming_assignee is None
            and not existing_is_human
        )
        if incoming_assignee is not None:
            effective_assignee = incoming_assignee
            effective_assignee_kind = "agent"
            effective_assignee_person = None
            effective_is_human = False
        elif clears_agent_assignee:
            effective_assignee = None
            effective_assignee_kind = "agent"
            effective_assignee_person = None
            effective_is_human = False
        else:
            effective_assignee = existing["assignee_id"]
            effective_assignee_kind = (existing["assignee_kind"] or "agent").strip()
            effective_assignee_person = existing["assignee_person_id"]
            effective_is_human = existing_is_human
        effective_priority = priority if priority is not None else existing["priority"]
        effective_lease = (
            None
            if effective_is_human
            else lease_after_status_change(
                old_status, new_status, existing["lease_until"], ts
            )
        )
        # Back in the queue, or restarted after a block, the task gets a new run; evidence of
        # the old one comes too late.
        agent_reassigned = (
            incoming_assignee is not None
            and existing["assignee_id"] is not None
            and incoming_assignee != existing["assignee_id"]
        )
        ends_run = (
            new_status in ("queued", "requeued")
            or (
                old_status == "blocked"
                and new_status in ("dispatched", "accepted", "running")
            )
            or agent_reassigned
        )
        if ends_run:
            (
                effective_fork_id,
                effective_fork_id_host,
                effective_fork_id_at,
                effective_target_head,
                effective_target_head_source,
                effective_target_head_host,
                effective_target_head_at,
                effective_target_head_stage,
            ) = _cleared_link_fields(
                existing["target_head"],
                existing["target_head_source"],
                existing["target_head_host"],
                existing["target_head_at"],
                existing["target_head_stage"],
            )
        else:
            effective_fork_id = existing["fork_id"]
            effective_fork_id_host = existing["fork_id_host"]
            effective_fork_id_at = existing["fork_id_at"]
            effective_target_head = existing["target_head"]
            effective_target_head_source = existing["target_head_source"]
            effective_target_head_host = existing["target_head_host"]
            effective_target_head_at = existing["target_head_at"]
            effective_target_head_stage = downgrade_target_head_stage(
                old_status,
                new_status,
                existing["target_head_stage"],
                existing["target_head_source"],
            )

        resolved_is_human = (
            is_human if isinstance(is_human, bool) else _is_human_actor(actor)
        )
        resolved_host_id = _non_empty_trimmed(host_id)
        target_head_audit: dict[str, Any] | None = None
        if target_head is not None and (not ends_run or resolved_is_human):
            (
                effective_target_head,
                effective_target_head_source,
                effective_target_head_host,
                effective_target_head_at,
                effective_target_head_stage,
                target_head_audit,
            ) = resolve_target_head_update(
                existing_head=effective_target_head,
                existing_source=effective_target_head_source,
                existing_host=effective_target_head_host,
                existing_at=effective_target_head_at,
                existing_stage=effective_target_head_stage,
                existing_status=old_status,
                target_status=new_status,
                incoming_target_head=target_head,
                is_human=resolved_is_human,
                host_id=resolved_host_id,
                ts=ts,
                allow_human_clear=True,
            )

        conn.execute(
            """
            UPDATE tasks
            SET status = ?,
                attempt = ?,
                close_reason = ?,
                assignee_id = ?,
                assignee_kind = ?,
                assignee_person_id = ?,
                priority = ?,
                lease_until = ?,
                fork_id = ?,
                fork_id_host = ?,
                fork_id_at = ?,
                target_head = ?,
                target_head_source = ?,
                target_head_host = ?,
                target_head_at = ?,
                target_head_stage = ?,
                last_progress_at = ?,
                version = version + 1,
                updated_at = ?
            WHERE task_id = ?
            """,
            (
                new_status,
                new_attempt,
                effective_close_reason,
                effective_assignee,
                effective_assignee_kind,
                effective_assignee_person,
                effective_priority,
                effective_lease,
                effective_fork_id,
                effective_fork_id_host,
                effective_fork_id_at,
                effective_target_head,
                effective_target_head_source,
                effective_target_head_host,
                effective_target_head_at,
                effective_target_head_stage,
                ts,
                ts,
                task_id,
            ),
        )

        audit_detail: dict[str, Any] = {
            "from": old_status,
            "to": new_status,
        }
        if close_reason is not None:
            audit_detail["close_reason"] = close_reason
        if effective_assignee != existing["assignee_id"]:
            if existing["assignee_id"]:
                audit_detail["previous_assignee_id"] = existing["assignee_id"]
            audit_detail["assignee_id"] = effective_assignee
        if priority is not None and priority != existing["priority"]:
            audit_detail["priority"] = priority
        if existing["fork_id"] and ends_run:
            audit_detail["previous_fork_id"] = existing["fork_id"]

        conn.execute(
            """
            INSERT INTO task_audit (task_id, at, actor, event, detail)
            VALUES (?, ?, ?, ?, ?)
            """,
            (
                task_id,
                ts,
                actor,
                "transition",
                json.dumps(audit_detail, ensure_ascii=False),
            ),
        )
        if target_head_audit is not None:
            conn.execute(
                """
                INSERT INTO task_audit (task_id, at, actor, event, detail)
                VALUES (?, ?, ?, 'target_head_updated', ?)
                """,
                (
                    task_id,
                    ts,
                    actor,
                    json.dumps(target_head_audit, ensure_ascii=False),
                ),
            )

        if old_status == "blocked" and new_status != "blocked":
            if new_status == "cancelled":
                unblock_resolution = f"과제 {task_id} 취소로 자동 종료되었습니다."
            elif close_reason and close_reason.strip():
                unblock_resolution = f"차단 해제({new_status}): {close_reason.strip()}"
            else:
                unblock_resolution = (
                    f"과제 {task_id}가 'blocked'에서 '{new_status}'로 전이되어 차단 해제되었습니다."
                )
            _close_auto_blocker_threads(conn, task_id, actor, unblock_resolution, ts)

        if new_status == "cancelled" and old_status != "cancelled":
            _notify_cancelled_dependency_dependents(
                conn, task_id, actor, close_reason, ts
            )

        if new_status == "blocked":
            open_blocker = conn.execute(
                """
                SELECT thread_id FROM threads
                WHERE task_id = ?
                  AND kind = 'blocker'
                  AND status IN ('open', 'needs_human')
                LIMIT 1
                """,
                (task_id,),
            ).fetchone()
            if open_blocker is None:
                auto_thread_id = new_id("THR-")
                conn.execute(
                    """
                    INSERT INTO threads (
                        thread_id, project_id, area_id, related_areas, milestone_id,
                        task_id, kind, severity, status, title, created_by,
                        created_at, updated_at
                    ) VALUES (?, ?, ?, ?, ?, ?, 'blocker', 'critical', 'needs_human', ?, ?, ?, ?)
                    """,
                    (
                        auto_thread_id,
                        existing["project_id"],
                        existing["area_id"],
                        json.dumps([existing["area_id"]], ensure_ascii=False),
                        existing["milestone_id"],
                        task_id,
                        f"[blocked] {existing['title']}",
                        "teamd",
                        ts,
                        ts,
                    ),
                )
                reason_text = (
                    close_reason
                    or f"과제 {task_id}가 '{old_status}'에서 'blocked'로 전이되어 자동 개설되었습니다."
                )
                conn.execute(
                    """
                    INSERT INTO thread_comments (
                        comment_id, thread_id, author, body, mentions, evidence_ref, created_at
                    ) VALUES (?, ?, ?, ?, '[]', ?, ?)
                    """,
                    (
                        new_id("CMT-"),
                        auto_thread_id,
                        actor,
                        reason_text,
                        f"task:{task_id}",
                        ts,
                    ),
                )

    updated = get_task(conn, task_id)
    assert updated is not None
    if auto_thread_id is not None:
        updated["auto_thread_id"] = auto_thread_id
    if needs_target_head_hint(updated):
        updated["target_head_hint"] = TARGET_HEAD_HINT
    return updated


def list_task_audit(conn: sqlite3.Connection, task_id: str) -> list[dict[str, Any]]:
    exists = conn.execute(
        "SELECT 1 FROM tasks WHERE task_id = ?", (task_id,)
    ).fetchone()
    if exists is None:
        raise LookupError(f"Task not found: {task_id}")
    rows = conn.execute(
        "SELECT seq, task_id, at, actor, event, detail FROM task_audit WHERE task_id = ? ORDER BY seq ASC",
        (task_id,),
    ).fetchall()
    result = []
    for r in rows:
        d = dict(r)
        d["detail"] = _parse_json(d.get("detail"), d.get("detail"))
        result.append(d)
    return result


def compute_milestone_health(
    status: str,
    due_at: int | str | None,
    total_count: int,
    done_count: int,
    blocked_count: int,
    now: int | None = None,
) -> dict[str, Any]:
    """Derive milestone health from human status, due timestamp, and countable tasks.

    The human-set ``status`` column is never mutated; ``health`` is computed on read.
    """
    current_ms = now_ms() if now is None else int(now)
    remaining_count = max(0, total_count - done_count)
    remaining_ratio = (remaining_count / total_count) if total_count > 0 else 0.0
    remaining_pct = round(remaining_ratio * 100) if total_count > 0 else 0
    human_at_risk = status == "at_risk"
    all_tasks_done = total_count > 0 and done_count == total_count

    # 0. cancelled: explicitly cancelled milestone is never done/late/at_risk
    if status == "cancelled":
        return {
            "health": "cancelled",
            "health_reasons": ["취소됨"],
            "days_left": None,
            "days_overdue": None,
        }

    # 1. done: explicitly marked done OR all countable tasks completed
    if status == "done" or all_tasks_done:
        reason = "완료 처리됨" if status == "done" else f"모든 과제 완료 ({done_count}/{total_count})"
        return {
            "health": "done",
            "health_reasons": [reason],
            "days_left": None,
            "days_overdue": None,
        }

    # 2. no_date: missing due date (unless human explicitly flagged at_risk)
    if due_at is None or (isinstance(due_at, str) and not due_at.strip()):
        if human_at_risk:
            reasons = ["담당자 위험 표시"]
            if blocked_count > 0:
                reasons.append(f"차단 과제 {blocked_count}건")
            return {
                "health": "at_risk",
                "health_reasons": reasons,
                "days_left": None,
                "days_overdue": None,
            }
        return {
            "health": "no_date",
            "health_reasons": ["마감일 미설정"],
            "days_left": None,
            "days_overdue": None,
        }

    due_ms = int(due_at)
    diff_ms = due_ms - current_ms
    is_past_due = due_ms < current_ms
    if is_past_due:
        overdue = (current_ms - due_ms) // _HEALTH_DAY_MS
        days_left = -overdue
        days_overdue = overdue
    elif diff_ms == 0:
        days_left = 0
        days_overdue = 0
    else:
        # Ceil so `now + N * DAY_MS` evaluated a few milliseconds later stays `N`.
        days_left = (diff_ms + _HEALTH_DAY_MS - 1) // _HEALTH_DAY_MS
        days_overdue = 0

    # 3. late: due date passed AND (remaining countable tasks > 0 OR zero countable tasks)
    if is_past_due and remaining_count > 0:
        reasons = [f"마감 {days_overdue}일 지남" if days_overdue > 0 else "마감 지남"]
        if blocked_count > 0:
            reasons.append(f"차단 과제 {blocked_count}건")
        if human_at_risk:
            reasons.append("담당자 위험 표시")
        return {
            "health": "late",
            "health_reasons": reasons,
            "days_left": days_left,
            "days_overdue": days_overdue,
        }
    if is_past_due and total_count == 0:
        reasons = ["할일 없이 마감이 지남"]
        if human_at_risk:
            reasons.append("담당자 위험 표시")
        return {
            "health": "late",
            "health_reasons": reasons,
            "days_left": days_left,
            "days_overdue": days_overdue,
        }

    # 4. at_risk: blocked near deadline, low progress near deadline, or human flag
    risk_reasons: list[str] = []
    if days_left <= HEALTH_AT_RISK_BLOCKED_DAYS and blocked_count > 0:
        risk_reasons.append(f"차단 과제 {blocked_count}건")
    if (
        days_left <= HEALTH_AT_RISK_LOW_PROGRESS_DAYS
        and total_count > 0
        and remaining_ratio > HEALTH_AT_RISK_REMAINING_RATIO
    ):
        risk_reasons.append(f"마감 {days_left}일 남음 · 잔여 {remaining_pct}%")
    if human_at_risk:
        risk_reasons.append("담당자 위험 표시")
    if risk_reasons:
        return {
            "health": "at_risk",
            "health_reasons": risk_reasons,
            "days_left": days_left,
            "days_overdue": days_overdue,
        }

    # 5. on_track
    return {
        "health": "on_track",
        "health_reasons": [],
        "days_left": days_left,
        "days_overdue": days_overdue,
    }


def list_milestones(
    conn: sqlite3.Connection, project_id: str | None = None
) -> list[dict[str, Any]]:
    params: list[Any] = []
    where_sql = ""
    if project_id:
        where_sql = "WHERE project_id = ?"
        params.append(project_id)

    ms_rows = conn.execute(
        f"SELECT * FROM milestones {where_sql} ORDER BY sort_order ASC, created_at ASC",
        params,
    ).fetchall()

    # Load tasks relevant to these projects/milestones
    task_where = "WHERE t.project_id = ?" if project_id else ""
    task_rows = conn.execute(
        f"""
        SELECT t.*, a.name AS area_name,
               d.last_seen_at AS _assignee_device_last_seen_at,
               d.status AS _assignee_device_status
        FROM tasks t
        LEFT JOIN areas a ON a.area_id = t.area_id
        LEFT JOIN members m ON m.peer_id = t.assignee_id
        LEFT JOIN devices d ON d.host_id = m.host_id
        {task_where}
        """,
        params,
    ).fetchall()

    # Map dependents across the project(s)
    dependents_map: dict[str, list[str]] = {}
    for tr in task_rows:
        if tr["status"] in CLOSED_TASK_STATUSES:
            continue
        deps = _parse_json(tr["depends_on"], [])
        for dep_id in deps:
            dependents_map.setdefault(dep_id, []).append(tr["task_id"])

    tasks_by_ms: dict[str, list[sqlite3.Row]] = {}
    for tr in task_rows:
        if tr["milestone_id"]:
            tasks_by_ms.setdefault(tr["milestone_id"], []).append(tr)

    due_changes_by_ms: dict[str, list[dict[str, Any]]] = {}
    if ms_rows:
        ms_id_list = [ms["milestone_id"] for ms in ms_rows]
        placeholders = ", ".join("?" for _ in ms_id_list)
        audit_rows = conn.execute(
            f"""
            SELECT milestone_id, field, old_value, new_value, actor, at
            FROM milestone_audit
            WHERE field = 'due_at' AND milestone_id IN ({placeholders})
            ORDER BY id ASC
            """,
            ms_id_list,
        ).fetchall()
        for ar in audit_rows:
            due_changes_by_ms.setdefault(ar["milestone_id"], []).append(
                {
                    "field": "due_at",
                    "old_value": ar["old_value"],
                    "new_value": ar["new_value"],
                    "actor": ar["actor"] or "human",
                    "at": ar["at"],
                }
            )

    now = now_ms()
    results: list[dict[str, Any]] = []
    for ms in ms_rows:
        m = dict(ms)
        m_tasks = tasks_by_ms.get(ms["milestone_id"], [])
        countable_tasks = [t for t in m_tasks if _counts_toward_progress(t)]
        total_count = len(countable_tasks)
        done_count = sum(
            1 for t in countable_tasks if t["status"] in DONE_PROGRESS_STATUSES
        )
        blocked_count = sum(1 for t in countable_tasks if t["status"] == "blocked")
        running_count = sum(
            1 for t in countable_tasks if t["status"] in ACTIVE_TASK_STATUSES
        )
        queued_count = sum(
            1 for t in countable_tasks if t["status"] in ("queued", "requeued")
        )
        verified_count = sum(1 for t in countable_tasks if t["status"] == "verified")
        pct = round((done_count / total_count) * 100) if total_count > 0 else 0

        # Area breakdown
        area_stats: dict[str, dict[str, Any]] = {}
        for t in countable_tasks:
            aname = t["area_name"] or t["area_id"]
            entry = area_stats.setdefault(
                aname,
                {
                    "area_id": t["area_id"],
                    "area_name": aname,
                    "done": 0,
                    "total": 0,
                    "blocked": 0,
                },
            )
            entry["total"] += 1
            if t["status"] in DONE_PROGRESS_STATUSES:
                entry["done"] += 1
            if t["status"] == "blocked":
                entry["blocked"] += 1

        # Bottlenecks: blocked tasks or active P0 tasks
        bottlenecks: list[dict[str, Any]] = []
        for t in m_tasks:
            if t["status"] == "blocked" or (
                t["priority"] == "P0" and t["status"] not in CLOSED_TASK_STATUSES
            ):
                waiting_ids = dependents_map.get(t["task_id"], [])
                bottlenecks.append(
                    {
                        "task_id": t["task_id"],
                        "title": t["title"],
                        "priority": t["priority"],
                        "status": t["status"],
                        "area_id": t["area_id"],
                        "area_name": t["area_name"] or t["area_id"],
                        "waiting_task_ids": waiting_ids,
                        "waiting_tasks": list(waiting_ids),
                    }
                )

        health = compute_milestone_health(
            status=str(m.get("status") or "planned"),
            due_at=m.get("due_at"),
            total_count=total_count,
            done_count=done_count,
            blocked_count=blocked_count,
            now=now,
        )

        m.update(
            {
                "start_at": m.get("start_at"),
                "sort_order": int(m.get("sort_order") or 0),
                "last_broadcast_at": m.get("last_broadcast_at"),
                "notified_count": int(m.get("notified_count") or 0),
                "done_count": done_count,
                "total_count": total_count,
                "blocked_count": blocked_count,
                "running_count": running_count,
                "queued_count": queued_count,
                "verified_count": verified_count,
                "pct": pct,
                "health": health["health"],
                "health_reasons": health["health_reasons"],
                "days_left": health["days_left"],
                "days_overdue": health["days_overdue"],
                "area_progress": list(area_stats.values()),
                "bottlenecks": bottlenecks,
                "due_changes": due_changes_by_ms.get(ms["milestone_id"], []),
                "first_due_at": (
                    due_changes_by_ms[ms["milestone_id"]][0]["old_value"]
                    if due_changes_by_ms.get(ms["milestone_id"])
                    else None
                ),
            }
        )
        results.append(m)
    return results


def create_milestone(conn: sqlite3.Connection, data: dict[str, Any]) -> dict[str, Any]:
    title = (data.get("title") or "").strip()
    if not title:
        raise ValueError("Milestone title is required.")

    project_id = data.get("project_id") or _default_project_id(conn)
    if not project_id:
        raise ValueError("project_id is required.")

    proj = conn.execute(
        "SELECT 1 FROM projects WHERE project_id = ?", (project_id,)
    ).fetchone()
    if proj is None:
        raise ValueError(f"Unknown project_id: {project_id}")

    status = data.get("status") or "planned"
    if status not in VALID_MILESTONE_STATUSES:
        raise ValueError(f"Invalid milestone status: {status}")

    milestone_id = data.get("milestone_id") or new_id("M-")
    goal_criteria = (data.get("goal_criteria") or "").strip()
    start_at = _parse_optional_int(data.get("start_at"), "start_at")
    due_at = _parse_optional_int(data.get("due_at"), "due_at")
    _validate_date_range(start_at, due_at)
    sort_order = _parse_sort_order(data.get("sort_order"), default=0)
    ts = now_ms()

    with transaction(conn):
        conn.execute(
            """
            INSERT INTO milestones (
                milestone_id, project_id, title, goal_criteria, start_at, due_at,
                status, sort_order, created_at, updated_at
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
            """,
            (
                milestone_id,
                project_id,
                title,
                goal_criteria,
                start_at,
                due_at,
                status,
                sort_order,
                ts,
                ts,
            ),
        )

    for m in list_milestones(conn, project_id=project_id):
        if m["milestone_id"] == milestone_id:
            return m
    raise RuntimeError("Failed to retrieve created milestone.")


def update_milestone(
    conn: sqlite3.Connection,
    milestone_id: str,
    data: dict[str, Any],
    actor: str | None = None,
) -> dict[str, Any]:
    existing = conn.execute(
        "SELECT * FROM milestones WHERE milestone_id = ?", (milestone_id,)
    ).fetchone()
    if existing is None:
        raise LookupError(f"Milestone not found: {milestone_id}")

    raw_actor = actor if actor is not None else data.get("actor")
    eff_actor = str(raw_actor).strip() if isinstance(raw_actor, str) else ""
    if not eff_actor:
        eff_actor = "human"
    old_status = existing["status"]
    old_start = existing["start_at"]
    old_due = existing["due_at"]
    audit_entries: list[tuple[str, str | None, str | None]] = []
    updates: dict[str, Any] = {}

    if "title" in data:
        title = (data.get("title") or "").strip()
        if not title:
            raise ValueError("Milestone title cannot be empty.")
        updates["title"] = title

    if "goal_criteria" in data:
        updates["goal_criteria"] = (data.get("goal_criteria") or "").strip()

    if "status" in data:
        status = data.get("status")
        if status not in VALID_MILESTONE_STATUSES:
            raise ValueError(f"Invalid milestone status: {status}")
        if status != old_status:
            audit_entries.append(("status", old_status, status))
        updates["status"] = status

    eff_start = old_start
    eff_due = old_due
    if "start_at" in data:
        eff_start = _parse_optional_int(data.get("start_at"), "start_at")
        if eff_start != old_start:
            audit_entries.append(
                (
                    "start_at",
                    str(old_start) if old_start is not None else None,
                    str(eff_start) if eff_start is not None else None,
                )
            )
        updates["start_at"] = eff_start
    if "due_at" in data:
        eff_due = _parse_optional_int(data.get("due_at"), "due_at")
        if eff_due != old_due:
            audit_entries.append(
                (
                    "due_at",
                    str(old_due) if old_due is not None else None,
                    str(eff_due) if eff_due is not None else None,
                )
            )
        updates["due_at"] = eff_due
    _validate_date_range(eff_start, eff_due)

    if "sort_order" in data:
        raw_sort = data.get("sort_order")
        if raw_sort is None or raw_sort == "":
            raise ValueError("sort_order must be an integer.")
        updates["sort_order"] = _parse_sort_order(raw_sort)

    if updates:
        ts = now_ms()
        set_clauses = [f"{col} = ?" for col in updates]
        set_clauses.append("updated_at = ?")
        params = list(updates.values()) + [ts, milestone_id]
        with transaction(conn):
            conn.execute(
                f"UPDATE milestones SET {', '.join(set_clauses)} WHERE milestone_id = ?",
                params,
            )
            for field, old_val, new_val in audit_entries:
                conn.execute(
                    """
                    INSERT INTO milestone_audit (milestone_id, field, old_value, new_value, actor, at)
                    VALUES (?, ?, ?, ?, ?, ?)
                    """,
                    (milestone_id, field, old_val, new_val, eff_actor, ts),
                )

    for m in list_milestones(conn, project_id=existing["project_id"]):
        if m["milestone_id"] == milestone_id:
            return m
    raise RuntimeError("Failed to retrieve updated milestone.")


def _build_task_tree(tasks: list[dict[str, Any]]) -> list[dict[str, Any]]:
    nodes: dict[str, dict[str, Any]] = {}
    ordered_ids: list[str] = []
    for t in tasks:
        node = dict(t)
        node["children"] = []
        tid = node["task_id"]
        nodes[tid] = node
        ordered_ids.append(tid)

    roots: list[dict[str, Any]] = []
    for tid in ordered_ids:
        node = nodes[tid]
        pid = node.get("parent_task_id")
        if pid and pid in nodes and pid != tid:
            nodes[pid]["children"].append(node)
        else:
            roots.append(node)
    return roots


def get_wbs(
    conn: sqlite3.Connection, project_id: str | None = None
) -> dict[str, Any]:
    milestones = list_milestones(conn, project_id=project_id)
    tasks = list_tasks(conn, project_id=project_id)

    ms_ids = {m["milestone_id"] for m in milestones}
    tasks_by_ms: dict[str, list[dict[str, Any]]] = {mid: [] for mid in ms_ids}
    unscheduled_flat: list[dict[str, Any]] = []

    edges: list[dict[str, str]] = []
    timestamps: list[int] = []

    for m in milestones:
        if m.get("start_at") is not None:
            timestamps.append(int(m["start_at"]))
        if m.get("due_at") is not None:
            timestamps.append(int(m["due_at"]))

    for t in tasks:
        if t.get("start_at") is not None:
            timestamps.append(int(t["start_at"]))
        if t.get("due_at") is not None:
            timestamps.append(int(t["due_at"]))
        for dep in t.get("depends_on") or []:
            edges.append({"from_task_id": dep, "to_task_id": t["task_id"]})
        mid = t.get("milestone_id")
        if mid and mid in tasks_by_ms:
            tasks_by_ms[mid].append(t)
        else:
            unscheduled_flat.append(t)

    wbs_milestones: list[dict[str, Any]] = []
    for m in milestones:
        m_entry = dict(m)
        m_entry["tasks"] = _build_task_tree(tasks_by_ms.get(m["milestone_id"], []))
        wbs_milestones.append(m_entry)

    wbs_range = {
        "min_start_at": min(timestamps) if timestamps else None,
        "max_due_at": max(timestamps) if timestamps else None,
    }

    return {
        "project_id": project_id or _default_project_id(conn),
        "milestones": wbs_milestones,
        "unscheduled_tasks": _build_task_tree(unscheduled_flat),
        "edges": edges,
        "range": wbs_range,
    }


def record_milestone_broadcast(
    conn: sqlite3.Connection,
    milestone_id: str,
    notified_count: int,
    now: int | None = None,
) -> dict[str, Any]:
    existing = conn.execute(
        "SELECT project_id FROM milestones WHERE milestone_id = ?",
        (milestone_id,),
    ).fetchone()
    if existing is None:
        raise LookupError(f"Milestone not found: {milestone_id}")

    ts = now if now is not None else now_ms()
    count = max(0, int(notified_count))

    with transaction(conn):
        conn.execute(
            """
            UPDATE milestones
            SET last_broadcast_at = ?,
                notified_count = ?,
                updated_at = ?
            WHERE milestone_id = ?
            """,
            (ts, count, ts, milestone_id),
        )

    for m in list_milestones(conn, project_id=existing["project_id"]):
        if m["milestone_id"] == milestone_id:
            return m
    raise RuntimeError("Failed to retrieve updated milestone.")


def list_areas(
    conn: sqlite3.Connection, project_id: str | None = None
) -> list[dict[str, Any]]:
    params: list[Any] = []
    where_sql = ""
    if project_id:
        where_sql = "WHERE project_id = ?"
        params.append(project_id)

    rows = conn.execute(
        f"SELECT * FROM areas {where_sql} ORDER BY created_at ASC", params
    ).fetchall()

    id_to_name = {r["area_id"]: r["name"] for r in rows}

    task_where = "WHERE t.project_id = ?" if project_id else ""
    task_rows = conn.execute(
        f"""
        SELECT t.task_id, t.area_id, t.title, t.branch, t.status, t.priority,
               t.pr_number, t.assignee_id, t.proposed_by_person_id, t.approved_at,
               m.display_name AS assignee_name
        FROM tasks t
        LEFT JOIN members m ON m.peer_id = t.assignee_id
        {task_where}
        ORDER BY t.created_at DESC
        """,
        params,
    ).fetchall()

    sub_by_area: dict[str, list[dict[str, Any]]] = {}
    counts_by_area: dict[str, dict[str, int]] = {}
    for tr in task_rows:
        aid = tr["area_id"]
        if _counts_toward_progress(tr):
            c = counts_by_area.setdefault(
                aid, {"total": 0, "done": 0, "active": 0, "blocked": 0}
            )
            c["total"] += 1
            if tr["status"] in DONE_PROGRESS_STATUSES:
                c["done"] += 1
            if tr["status"] in ACTIVE_TASK_STATUSES:
                c["active"] += 1
            if tr["status"] == "blocked":
                c["blocked"] += 1

        branch = tr["branch"] or ""
        if branch.startswith("task/") or tr["status"] not in CLOSED_TASK_STATUSES:
            sub_by_area.setdefault(aid, []).append(
                {
                    "task_id": tr["task_id"],
                    "title": tr["title"],
                    "branch": branch,
                    "status": tr["status"],
                    "priority": tr["priority"],
                    "pr_number": tr["pr_number"],
                    "assignee_id": tr["assignee_id"],
                    "assignee_name": tr["assignee_name"],
                }
            )

    result: list[dict[str, Any]] = []
    for r in rows:
        d = dict(r)
        d["scope_globs"] = _parse_json(d.get("scope_globs"), [])
        merge_order = _parse_json(d.get("merge_order"), [])
        d["merge_order"] = merge_order
        d["merge_order_names"] = [id_to_name.get(ref, ref) for ref in merge_order]
        d["sub_branches"] = sub_by_area.get(r["area_id"], [])
        d["task_counts"] = counts_by_area.get(
            r["area_id"], {"total": 0, "done": 0, "active": 0, "blocked": 0}
        )
        result.append(d)
    return result


INVALID_AREA_BRANCH_MSG = "브랜치 이름에는 영어, 숫자, -, /만 쓸 수 있어요"
_SAFE_BRANCH_CHARS = frozenset(
    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_-./"
)
_UNSAFE_BRANCH_CHARS = frozenset("~^:?*[")


def is_safe_git_branch_ref(branch: str) -> bool:
    """Return true when ``branch`` is safe to pass to git as a branch/ref argument."""
    if not branch or len(branch) > 255:
        return False
    if branch.startswith(("-", "/", ".")) or branch.endswith(("/", ".", ".lock")):
        return False
    if any(tok in branch for tok in ("..", "//", "@{", "\\")):
        return False
    if any(
        c.isspace() or ord(c) < 32 or ord(c) == 127 or c in _UNSAFE_BRANCH_CHARS
        for c in branch
    ):
        return False
    return all(c in _SAFE_BRANCH_CHARS for c in branch)


def _derive_area_branch(name: str, area_id: str, existing_branches: set[str]) -> str:
    direct = f"area/{name}"
    if is_safe_git_branch_ref(direct) and direct not in existing_branches:
        return direct
    if name.isascii():
        slug_parts: list[str] = []
        prev_sep = False
        for ch in name:
            if ch.isascii() and (ch.isalnum() or ch in "_./"):
                slug_parts.append(ch)
                prev_sep = False
            elif not prev_sep and slug_parts:
                slug_parts.append("-")
                prev_sep = True
        slug = "".join(slug_parts).strip("-./")
        if slug:
            candidate = f"area/{slug}"
            if is_safe_git_branch_ref(candidate) and candidate not in existing_branches:
                return candidate
    fallback = f"area/{area_id.lower()}"
    if is_safe_git_branch_ref(fallback) and fallback not in existing_branches:
        return fallback
    return f"area/{new_id('AREA-').lower()}"


def _is_default_all_area(name: str | None, scope_globs: Any) -> bool:
    if (name or "").strip() != DEFAULT_AREA_NAME:
        return False
    globs = (
        _parse_json(scope_globs, [])
        if not isinstance(scope_globs, list)
        else scope_globs
    )
    return (
        isinstance(globs, list)
        and len(globs) == 1
        and _normalize_glob(str(globs[0])) == "**"
    )


def _ensure_default_all_area(
    conn: sqlite3.Connection,
    project_id: str,
    default_branch: str | None = None,
    ts: int | None = None,
) -> sqlite3.Row:
    existing = conn.execute(
        "SELECT * FROM areas WHERE project_id = ? AND name = ? LIMIT 1",
        (project_id, DEFAULT_AREA_NAME),
    ).fetchone()
    if existing is not None:
        return existing
    proj = conn.execute(
        "SELECT default_branch FROM projects WHERE project_id = ?",
        (project_id,),
    ).fetchone()
    if proj is None:
        raise ValueError(f"Unknown project_id: {project_id}")
    branch = (default_branch or proj["default_branch"] or "main").strip() or "main"
    now = now_ms() if ts is None else int(ts)
    area_id = f"{project_id}-all"
    if conn.execute("SELECT 1 FROM areas WHERE area_id = ?", (area_id,)).fetchone():
        area_id = new_id("AREA-")
    conn.execute(
        """
        INSERT INTO areas (
            area_id, project_id, name, scope_globs, branch, branch_mode,
            owner_host_id, base_commit, merge_order, branch_state,
            head_sha, ahead_by, behind_by, open_pr_number, ci_status,
            mergeable_state, area_violation, last_synced_at,
            approved_by, approved_at, created_at
        ) VALUES (
            ?, ?, ?, ?, ?, 'direct',
            NULL, 'HEAD', '[]', 'provisioned',
            NULL, 0, 0, NULL, NULL,
            NULL, 0, NULL,
            'system', ?, ?
        )
        """,
        (
            area_id,
            project_id,
            DEFAULT_AREA_NAME,
            json.dumps(DEFAULT_AREA_GLOBS, ensure_ascii=False),
            branch,
            now,
            now,
        ),
    )
    row = conn.execute(
        "SELECT * FROM areas WHERE area_id = ?", (area_id,)
    ).fetchone()
    assert row is not None
    return row


def create_area(conn: sqlite3.Connection, data: dict[str, Any]) -> dict[str, Any]:
    name = (data.get("name") or "").strip()
    if not name:
        raise ValueError("Area name is required.")

    project_id = data.get("project_id") or _default_project_id(conn)
    if not project_id:
        raise ValueError("project_id is required.")

    proj = conn.execute(
        "SELECT 1 FROM projects WHERE project_id = ?", (project_id,)
    ).fetchone()
    if proj is None:
        raise ValueError(f"Unknown project_id: {project_id}")

    raw_globs = data.get("scope_globs")
    if isinstance(raw_globs, str):
        scope_globs = [g.strip() for g in raw_globs.split(",") if g.strip()]
    elif isinstance(raw_globs, list):
        scope_globs = [str(g).strip() for g in raw_globs if str(g).strip()]
    else:
        scope_globs = []
    if not scope_globs:
        raise ValueError("scope_globs must contain at least one glob pattern.")

    branch_mode = data.get("branch_mode") or "two_tier"
    if branch_mode not in VALID_BRANCH_MODES:
        raise ValueError(f"Invalid branch_mode: {branch_mode}")

    # Static glob overlap check against existing areas in the same project
    existing_areas = conn.execute(
        "SELECT area_id, name, scope_globs, branch FROM areas WHERE project_id = ?",
        (project_id,),
    ).fetchall()
    existing_branches: set[str] = {
        str(ex["branch"]) for ex in existing_areas if ex["branch"]
    }
    for ng in scope_globs:
        norm_ng = _normalize_glob(ng)
        if norm_ng in ("*", "**", "**/*"):
            raise ValueError(f"Overly broad scope glob rejected: {ng}")
    for ex in existing_areas:
        if ex["name"] == name:
            raise ValueError(f"Area '{name}' already exists in project '{project_id}'.")
        if _is_default_all_area(ex["name"], ex["scope_globs"]):
            continue
        ex_globs = _parse_json(ex["scope_globs"], [])
        for ng in scope_globs:
            for eg in ex_globs:
                if globs_overlap(ng, eg):
                    raise ValueError(
                        f"Scope glob overlap: '{ng}' overlaps with area '{ex['name']}' ('{eg}')."
                    )

    area_id = data.get("area_id") or new_id("AREA-")
    raw_branch = data.get("branch")
    if raw_branch is None or raw_branch == "":
        branch = _derive_area_branch(name, area_id, existing_branches)
    else:
        branch = str(raw_branch)
        if not is_safe_git_branch_ref(branch):
            raise ValueError(INVALID_AREA_BRANCH_MSG)
    base_commit = data.get("base_commit") or "9c1e4a2"
    merge_order = data.get("merge_order") or []
    if not isinstance(merge_order, list):
        raise ValueError("merge_order must be a list.")

    ts = now_ms()
    with transaction(conn):
        conn.execute(
            """
            INSERT INTO areas (
                area_id, project_id, name, scope_globs, branch, branch_mode,
                owner_host_id, base_commit, merge_order, branch_state,
                head_sha, ahead_by, behind_by, open_pr_number, ci_status,
                mergeable_state, area_violation, last_synced_at,
                approved_by, approved_at, created_at
            ) VALUES (
                ?, ?, ?, ?, ?, ?,
                ?, ?, ?, 'provisioned',
                ?, 0, 0, NULL, NULL,
                NULL, 0, NULL,
                NULL, NULL, ?
            )
            """,
            (
                area_id,
                project_id,
                name,
                json.dumps(scope_globs, ensure_ascii=False),
                branch,
                branch_mode,
                data.get("owner_host_id"),
                base_commit,
                json.dumps(merge_order, ensure_ascii=False),
                data.get("head_sha") or base_commit,
                ts,
            ),
        )

    for a in list_areas(conn, project_id=project_id):
        if a["area_id"] == area_id:
            return a
    raise RuntimeError("Failed to retrieve created area.")


def approve_area(
    conn: sqlite3.Connection, area_id: str, approved_by: str = "human"
) -> dict[str, Any]:
    row = _resolve_area_row(conn, area_id)
    if row is None:
        raise LookupError(f"Area not found: {area_id}")
    approver = (approved_by or "human").strip() or "human"
    ts = now_ms()
    with transaction(conn):
        conn.execute(
            "UPDATE areas SET approved_by = ?, approved_at = ? WHERE area_id = ?",
            (approver, ts, row["area_id"]),
        )
    for a in list_areas(conn, project_id=row["project_id"]):
        if a["area_id"] == row["area_id"]:
            return a
    raise RuntimeError("Failed to retrieve approved area.")


def _attach_thread_impact(
    d: dict[str, Any], id_to_name: dict[str, str]
) -> dict[str, Any]:
    related = _parse_json(d.get("related_areas"), [])
    d["related_areas"] = related
    related_area_names = [id_to_name.get(aid, aid) for aid in related]
    d["related_area_names"] = related_area_names

    if related_area_names:
        impact_areas = list(related_area_names)
    elif d.get("area_name"):
        impact_areas = [d["area_name"]]
    else:
        impact_areas = []

    task_milestone_id = d.pop("_task_milestone_id", None)
    effective_milestone_id = d.get("milestone_id") or task_milestone_id

    d["impact"] = {
        "milestone_id": effective_milestone_id,
        "milestone_title": d.get("milestone_title"),
        "areas": impact_areas,
        "task_id": d.get("task_id"),
        "task_title": d.get("task_title"),
        "task_status": d.get("task_status"),
        "pr_number": d.get("task_pr_number"),
    }
    return d


def list_threads(
    conn: sqlite3.Connection,
    project_id: str | None = None,
    area_id: str | None = None,
    kind: str | None = None,
    status: str | None = None,
) -> list[dict[str, Any]]:
    clauses: list[str] = []
    params: list[Any] = []
    if project_id:
        clauses.append("th.project_id = ?")
        params.append(project_id)
    if kind:
        clauses.append("th.kind = ?")
        params.append(kind)
    if status:
        clauses.append("th.status = ?")
        params.append(status)

    where_sql = f"WHERE {' AND '.join(clauses)}" if clauses else ""
    rows = conn.execute(
        f"""
        SELECT
            th.*,
            a.name AS area_name,
            ms.title AS milestone_title,
            t.title AS task_title,
            t.status AS task_status,
            t.pr_number AS task_pr_number,
            t.milestone_id AS _task_milestone_id,
            (SELECT COUNT(*) FROM thread_comments tc WHERE tc.thread_id = th.thread_id) AS comment_count
        FROM threads th
        LEFT JOIN areas a ON a.area_id = th.area_id
        LEFT JOIN tasks t ON t.task_id = th.task_id
        LEFT JOIN milestones ms ON ms.milestone_id = COALESCE(th.milestone_id, t.milestone_id)
        {where_sql}
        ORDER BY th.updated_at DESC, th.created_at DESC
        """,
        params,
    ).fetchall()

    area_rows = conn.execute("SELECT area_id, name FROM areas").fetchall()
    id_to_name = {r["area_id"]: r["name"] for r in area_rows}

    result: list[dict[str, Any]] = []
    for r in rows:
        d = _attach_thread_impact(dict(r), id_to_name)
        related = d["related_areas"]

        if area_id:
            if area_id in ("common", "null", "none"):
                if d["area_id"] is not None:
                    continue
            else:
                if (
                    d["area_id"] != area_id
                    and d["area_name"] != area_id
                    and area_id not in related
                    and area_id not in d["related_area_names"]
                ):
                    continue
        result.append(d)
    return result


def get_thread_detail(conn: sqlite3.Connection, thread_id: str) -> dict[str, Any]:
    rows = conn.execute(
        """
        SELECT
            th.*,
            a.name AS area_name,
            ms.title AS milestone_title,
            t.title AS task_title,
            t.status AS task_status,
            t.pr_number AS task_pr_number,
            t.milestone_id AS _task_milestone_id,
            (SELECT COUNT(*) FROM thread_comments tc WHERE tc.thread_id = th.thread_id) AS comment_count
        FROM threads th
        LEFT JOIN areas a ON a.area_id = th.area_id
        LEFT JOIN tasks t ON t.task_id = th.task_id
        LEFT JOIN milestones ms ON ms.milestone_id = COALESCE(th.milestone_id, t.milestone_id)
        WHERE th.thread_id = ?
        """,
        (thread_id,),
    ).fetchall()
    if not rows:
        raise LookupError(f"Thread not found: {thread_id}")

    area_rows = conn.execute("SELECT area_id, name FROM areas").fetchall()
    id_to_name = {r["area_id"]: r["name"] for r in area_rows}

    thread = _attach_thread_impact(dict(rows[0]), id_to_name)

    c_rows = conn.execute(
        "SELECT * FROM thread_comments WHERE thread_id = ? ORDER BY created_at ASC",
        (thread_id,),
    ).fetchall()
    comments = []
    for cr in c_rows:
        cd = dict(cr)
        cd["mentions"] = _parse_json(cd.get("mentions"), [])
        comments.append(cd)

    return {"thread": thread, "comments": comments}


def create_thread(conn: sqlite3.Connection, data: dict[str, Any]) -> dict[str, Any]:
    title = (data.get("title") or "").strip()
    if not title:
        raise ValueError("Thread title is required.")

    project_id = data.get("project_id") or _default_project_id(conn)
    if not project_id:
        raise ValueError("project_id is required.")

    kind = data.get("kind") or "agreement"
    if kind not in VALID_THREAD_KINDS:
        raise ValueError(f"Invalid thread kind: {kind}")

    severity = data.get("severity") or "warn"
    if severity not in VALID_THREAD_SEVERITIES:
        raise ValueError(f"Invalid thread severity: {severity}")

    status = data.get("status") or "open"
    if status not in VALID_THREAD_STATUSES:
        raise ValueError(f"Invalid thread status: {status}")

    area_id = data.get("area_id")
    if area_id:
        arow = _resolve_area_row(conn, area_id, project_id=project_id)
        if arow is None:
            raise ValueError(f"Unknown area_id: {area_id}")
        area_id = arow["area_id"]

    related_areas = data.get("related_areas") or ([] if not area_id else [area_id])
    if not isinstance(related_areas, list):
        raise ValueError("related_areas must be a list.")

    thread_id = data.get("thread_id") or new_id("THR-")
    created_by = data.get("created_by") or "human"
    ts = now_ms()
    initial_body = (data.get("body") or "").strip()

    with transaction(conn):
        conn.execute(
            """
            INSERT INTO threads (
                thread_id, project_id, area_id, related_areas, milestone_id,
                task_id, kind, severity, status, title, created_by,
                resolution, decided_by, decided_at, created_at, updated_at
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
            """,
            (
                thread_id,
                project_id,
                area_id,
                json.dumps(related_areas, ensure_ascii=False),
                data.get("milestone_id"),
                data.get("task_id"),
                kind,
                severity,
                status,
                title,
                created_by,
                data.get("resolution"),
                data.get("decided_by"),
                data.get("decided_at"),
                ts,
                ts,
            ),
        )
        if initial_body:
            conn.execute(
                """
                INSERT INTO thread_comments (
                    comment_id, thread_id, author, body, mentions, evidence_ref, created_at
                ) VALUES (?, ?, ?, ?, ?, ?, ?)
                """,
                (
                    new_id("CMT-"),
                    thread_id,
                    created_by,
                    initial_body,
                    json.dumps(data.get("mentions") or [], ensure_ascii=False),
                    data.get("evidence_ref"),
                    ts,
                ),
            )
            if data.get("task_id"):
                conn.execute(
                    "UPDATE tasks SET last_progress_at = ? WHERE task_id = ?",
                    (ts, data.get("task_id")),
                )

    return get_thread_detail(conn, thread_id)["thread"]


def add_thread_comment(
    conn: sqlite3.Connection,
    thread_id: str,
    author: str,
    body: str,
    mentions: list[str] | None = None,
    evidence_ref: str | None = None,
) -> dict[str, Any]:
    body_clean = (body or "").strip()
    if not body_clean:
        raise ValueError("Comment body is required.")
    thread_row = conn.execute(
        "SELECT task_id FROM threads WHERE thread_id = ?", (thread_id,)
    ).fetchone()
    if thread_row is None:
        raise LookupError(f"Thread not found: {thread_id}")

    comment_id = new_id("CMT-")
    mentions_list = mentions if isinstance(mentions, list) else []
    author_clean = (author or "human").strip() or "human"
    ts = now_ms()

    with transaction(conn):
        conn.execute(
            """
            INSERT INTO thread_comments (
                comment_id, thread_id, author, body, mentions, evidence_ref, created_at
            ) VALUES (?, ?, ?, ?, ?, ?, ?)
            """,
            (
                comment_id,
                thread_id,
                author_clean,
                body_clean,
                json.dumps(mentions_list, ensure_ascii=False),
                evidence_ref,
                ts,
            ),
        )
        conn.execute(
            "UPDATE threads SET updated_at = ? WHERE thread_id = ?",
            (ts, thread_id),
        )
        if thread_row["task_id"]:
            conn.execute(
                "UPDATE tasks SET last_progress_at = ? WHERE task_id = ?",
                (ts, thread_row["task_id"]),
            )

    return {
        "comment_id": comment_id,
        "thread_id": thread_id,
        "author": author_clean,
        "body": body_clean,
        "mentions": mentions_list,
        "evidence_ref": evidence_ref,
        "created_at": ts,
    }


def resolve_thread(
    conn: sqlite3.Connection,
    thread_id: str,
    resolution: str,
    decided_by: str = "human",
    create_followup_task: bool = False,
    followup_title: str | None = None,
    followup_area_id: str | None = None,
) -> dict[str, Any]:
    res_clean = (resolution or "").strip()
    if not res_clean:
        raise ValueError("Resolution summary is required.")

    row = conn.execute(
        "SELECT * FROM threads WHERE thread_id = ?", (thread_id,)
    ).fetchone()
    if row is None:
        raise LookupError(f"Thread not found: {thread_id}")

    decider = (decided_by or "human").strip() or "human"
    ts = now_ms()
    followup_task: dict[str, Any] | None = None

    with transaction(conn):
        conn.execute(
            """
            UPDATE threads
            SET status = 'resolved',
                resolution = ?,
                decided_by = ?,
                decided_at = ?,
                updated_at = ?
            WHERE thread_id = ?
            """,
            (res_clean, decider, ts, ts, thread_id),
        )

        if create_followup_task:
            target_area_id = followup_area_id or row["area_id"]
            if not target_area_id:
                approved = conn.execute(
                    "SELECT area_id FROM areas WHERE project_id = ? AND approved_by IS NOT NULL ORDER BY created_at ASC LIMIT 1",
                    (row["project_id"],),
                ).fetchone()
                if approved is None:
                    raise ValueError("No approved area available for follow-up task.")
                target_area_id = approved["area_id"]
            followup_task = create_task(
                conn,
                {
                    "project_id": row["project_id"],
                    "milestone_id": row["milestone_id"],
                    "area_id": target_area_id,
                    "title": (followup_title or "").strip() or f"[후속] {row['title']}",
                    "priority": "P1",
                    "status": "queued",
                    "created_by": decider,
                },
            )

    detail = get_thread_detail(conn, thread_id)
    return {
        "thread": detail["thread"],
        "followup_task": followup_task,
    }


def _task_assignee_name_sql(conn: sqlite3.Connection) -> tuple[str, str]:
    """Return (assignee_name SQL expr, optional LEFT JOIN people clause) for alias ``t``/``m``."""
    has_person = "(t.assignee_person_id IS NOT NULL AND TRIM(t.assignee_person_id) != '')"
    if _table_exists(conn, "people"):
        human_val = "COALESCE(NULLIF(TRIM(hp.display_name), ''), TRIM(t.assignee_person_id))"
        people_join = "LEFT JOIN people hp ON hp.person_id = t.assignee_person_id"
    else:
        human_val = "TRIM(t.assignee_person_id)"
        people_join = ""
    name_expr = (
        "CASE "
        f"WHEN TRIM(t.assignee_person_id) = '{OWNER_PERSON_ID}' THEN '{OWNER_DISPLAY_NAME}' "
        f"WHEN {has_person} THEN {human_val} "
        "WHEN t.assignee_kind = 'human' THEN NULL "
        "ELSE m.display_name "
        "END AS assignee_name"
    )
    return name_expr, people_join


def list_inbox(
    conn: sqlite3.Connection,
    project_id: str | None = None,
    now: int | None = None,
) -> list[dict[str, Any]]:
    current_ms = now_ms() if now is None else int(now)
    items: list[dict[str, Any]] = []
    params: list[Any] = [project_id] if project_id else []
    proj_filter_a = "AND a.project_id = ?" if project_id else ""
    proj_filter_th = "AND th.project_id = ?" if project_id else ""
    proj_filter_t = "AND t.project_id = ?" if project_id else ""
    assignee_name_expr, people_join = _task_assignee_name_sql(conn)
    dev_cols = {
        r["name"] for r in conn.execute("PRAGMA table_info(devices)").fetchall()
    }
    has_member_evidence_available = "person_id" in dev_cols and _table_exists(
        conn, "evidence"
    )
    has_member_check_evidence_sql = (
        "EXISTS ("
        "SELECT 1 FROM evidence e "
        "JOIN devices d ON d.host_id = e.reporter_host_id "
        "WHERE e.task_id = t.task_id "
        "AND e.reject_reason = 'member_check_pending' "
        "AND d.person_id IS NOT NULL"
        ")"
        if has_member_evidence_available
        else "0"
    )
    has_task_audit = _table_exists(conn, "task_audit")
    latest_verifying_is_me_web_sql = (
        "COALESCE(("
        "SELECT json_extract(ta.detail, '$.via') "
        "FROM task_audit ta "
        "WHERE ta.task_id = t.task_id "
        "AND ta.event = 'transition' "
        "AND json_extract(ta.detail, '$.to') = 'verifying' "
        "ORDER BY ta.seq DESC "
        "LIMIT 1"
        "), '') = 'me_web'"
        if has_task_audit
        else "0"
    )
    has_member_check = has_member_evidence_available or has_task_audit
    member_check_cond = (
        f"({has_member_check_evidence_sql} OR {latest_verifying_is_me_web_sql})"
    )

    area_name_rows = conn.execute("SELECT area_id, name FROM areas").fetchall()
    id_to_name = {r["area_id"]: r["name"] for r in area_name_rows}

    # 1. area_approval
    area_rows = conn.execute(
        f"""
        SELECT a.*
        FROM areas a
        WHERE a.approved_by IS NULL {proj_filter_a}
        """,
        params,
    ).fetchall()
    for a in area_rows:
        globs = _parse_json(a["scope_globs"], [])
        items.append(
            {
                "id": f"inbox-area-{a['area_id']}",
                "kind": "area_approval",
                "severity": "warn",
                "title": f"영역 승인 대기: {a['name']} ({a['branch']})",
                "subtitle": f"scope: {', '.join(globs)} · mode: {a['branch_mode']}",
                "ref_id": a["area_id"],
                "area_id": a["area_id"],
                "area_name": a["name"],
                "created_at": a["created_at"],
                "meta": {
                    "branch": a["branch"],
                    "branch_mode": a["branch_mode"],
                    "scope_globs": globs,
                    "milestone_id": None,
                    "milestone_title": None,
                    "affected_areas": [a["name"]],
                    "task_id": None,
                    "task_title": None,
                    "pr_number": None,
                },
            }
        )

    # Load blocked tasks first so hub auto-created blocker threads fold into
    # one canonical `blocked_task` inbox item per task while keeping `decision`
    # and manual blocker threads separate.
    blk_rows = conn.execute(
        f"""
        SELECT t.*,
               a.name AS area_name,
               {assignee_name_expr},
               ms.title AS milestone_title
        FROM tasks t
        LEFT JOIN areas a ON a.area_id = t.area_id
        LEFT JOIN members m ON m.peer_id = t.assignee_id
        {people_join}
        LEFT JOIN milestones ms ON ms.milestone_id = t.milestone_id
        WHERE t.status = 'blocked' {proj_filter_t}
        """,
        params,
    ).fetchall()
    blocked_task_ids = {t["task_id"] for t in blk_rows if t["task_id"]}
    block_reasons = (
        _load_block_reasons(conn, list(blocked_task_ids)) if blocked_task_ids else {}
    )
    linked_blocker_threads: dict[str, list[str]] = {}
    critical_blocker_tasks: set[str] = set()

    # 2. thread (needs_human)
    th_rows = conn.execute(
        f"""
        SELECT th.*,
               a.name AS area_name,
               ms.title AS milestone_title,
               t.title AS task_title,
               t.pr_number AS task_pr_number,
               t.milestone_id AS task_milestone_id,
               (SELECT COUNT(*) FROM thread_comments tc WHERE tc.thread_id = th.thread_id) AS comment_count
        FROM threads th
        LEFT JOIN areas a ON a.area_id = th.area_id
        LEFT JOIN tasks t ON t.task_id = th.task_id
        LEFT JOIN milestones ms ON ms.milestone_id = COALESCE(th.milestone_id, t.milestone_id)
        WHERE th.status = 'needs_human' {proj_filter_th}
        ORDER BY COALESCE(th.updated_at, th.created_at) DESC, th.thread_id DESC
        """,
        params,
    ).fetchall()
    for th in th_rows:
        if (
            th["kind"] == "blocker"
            and th["created_by"] == "teamd"
            and th["task_id"] in blocked_task_ids
        ):
            tid_task = th["task_id"]
            if th["thread_id"]:
                linked_blocker_threads.setdefault(tid_task, []).append(th["thread_id"])
            if (th["severity"] or "warn") == "critical":
                critical_blocker_tasks.add(tid_task)
            continue
        related = _parse_json(th["related_areas"], [])
        related_names = [id_to_name.get(aid, aid) for aid in related]
        if related_names:
            affected_areas = related_names
        elif th["area_name"]:
            affected_areas = [th["area_name"]]
        else:
            affected_areas = []
        items.append(
            {
                "id": f"inbox-thread-{th['thread_id']}",
                "kind": "thread",
                "severity": th["severity"] or "warn",
                "title": th["title"],
                "subtitle": f"{th['kind']} · 코멘트 {th['comment_count']}건 · 작성: {th['created_by']}",
                "ref_id": th["thread_id"],
                "area_id": th["area_id"],
                "area_name": th["area_name"] or "공용",
                "created_at": th["updated_at"] or th["created_at"],
                "meta": {
                    "thread_kind": th["kind"],
                    "milestone_id": th["milestone_id"] or th["task_milestone_id"],
                    "milestone_title": th["milestone_title"],
                    "affected_areas": affected_areas,
                    "task_id": th["task_id"],
                    "task_title": th["task_title"],
                    "pr_number": th["task_pr_number"],
                    "comment_count": th["comment_count"],
                },
            }
        )

    # 3. blocked_task
    for t in blk_rows:
        tid = t["task_id"]
        sev = (
            "critical"
            if (t["priority"] == "P0" or tid in critical_blocker_tasks)
            else "warn"
        )
        area_label = t["area_name"] or t["area_id"]
        assignee = (t["assignee_name"] or "").strip() or "미배정"
        attempt = t["attempt"]
        reworks = t["reworks"]
        block_reason = block_reasons.get(tid)
        linked_threads = linked_blocker_threads.get(tid, [])
        primary_thread_id = linked_threads[0] if linked_threads else None
        subtitle = _format_blocked_subtitle(block_reason, assignee, attempt, reworks)
        items.append(
            {
                "id": f"inbox-blocked-{tid}",
                "kind": "blocked_task",
                "severity": sev,
                "title": f"[{t['priority']}] 막힘: {t['title']}",
                "subtitle": subtitle,
                "ref_id": tid,
                "area_id": t["area_id"],
                "area_name": area_label,
                "created_at": t["updated_at"] or t["created_at"],
                "task_id": tid,
                "thread_id": primary_thread_id,
                "linked_thread_ids": linked_threads,
                "block_reason": block_reason,
                "meta": {
                    "priority": t["priority"],
                    "attempt": attempt,
                    "reworks": reworks,
                    "milestone_id": t["milestone_id"],
                    "milestone_title": t["milestone_title"],
                    "affected_areas": [area_label] if area_label else [],
                    "task_id": tid,
                    "task_title": t["title"],
                    "thread_id": primary_thread_id,
                    "linked_thread_ids": linked_threads,
                    "block_reason": block_reason,
                    "pr_number": t["pr_number"],
                },
            }
        )

    # 4. merge_pr (verified tasks awaiting their merge, or a person when there is no PR)
    ver_rows = conn.execute(
        f"""
        SELECT t.*,
               a.name AS area_name,
               {assignee_name_expr},
               ms.title AS milestone_title
        FROM tasks t
        LEFT JOIN areas a ON a.area_id = t.area_id
        LEFT JOIN members m ON m.peer_id = t.assignee_id
        {people_join}
        LEFT JOIN milestones ms ON ms.milestone_id = t.milestone_id
        WHERE t.status = 'verified' {proj_filter_t}
        """,
        params,
    ).fetchall()
    cutoff_24h = current_ms - 24 * 3600 * 1000
    for t in ver_rows:
        if t["task_id"] in blocked_task_ids:
            continue
        sla_breached = (t["updated_at"] or t["created_at"]) < cutoff_24h
        area_label = t["area_name"] or t["area_id"]
        assignee = (t["assignee_name"] or "").strip() or "미배정"
        items.append(
            {
                "id": f"inbox-merge-{t['task_id']}",
                "kind": "merge_pr",
                "severity": "warn" if sla_breached else "info",
                "title": (
                    f"머지 승인 대기: {t['title']} (PR #{t['pr_number']})"
                    if t["pr_number"]
                    else f"완료 확인 대기: {t['title']} (연결된 PR 없음)"
                ),
                "subtitle": f"영역: {area_label} · 담당: {assignee}",
                "ref_id": t["task_id"],
                "area_id": t["area_id"],
                "area_name": area_label,
                "created_at": t["updated_at"] or t["created_at"],
                "meta": {
                    "milestone_id": t["milestone_id"],
                    "milestone_title": t["milestone_title"],
                    "affected_areas": [area_label] if area_label else [],
                    "task_id": t["task_id"],
                    "task_title": t["title"],
                    "pr_number": t["pr_number"],
                    "branch": t["branch"],
                    "sla_breached": sla_breached,
                },
            }
        )

    # 5. member_check (verifying tasks carrying evidence from an invited member device,
    # or marked done by an invited member via /me web "다 했어요")
    if has_member_check:
        member_check_rows = conn.execute(
            f"""
            SELECT t.*,
                   a.name AS area_name,
                   {assignee_name_expr},
                   ms.title AS milestone_title,
                   CASE WHEN {has_member_check_evidence_sql} THEN 1 ELSE 0 END AS has_member_evidence
            FROM tasks t
            LEFT JOIN areas a ON a.area_id = t.area_id
            LEFT JOIN members m ON m.peer_id = t.assignee_id
            {people_join}
            LEFT JOIN milestones ms ON ms.milestone_id = t.milestone_id
            WHERE t.status = 'verifying'
              AND {member_check_cond} {proj_filter_t}
            """,
            params,
        ).fetchall()
        for t in member_check_rows:
            if t["task_id"] in blocked_task_ids:
                continue
            area_label = t["area_name"] or t["area_id"]
            assignee = (t["assignee_name"] or "").strip() or "미배정"
            has_member_evidence = bool(t["has_member_evidence"])
            subtitle = (
                f"영역: {area_label} · 담당: {assignee}"
                " · 주인 컴퓨터의 검증 또는 확인이 필요합니다"
                if has_member_evidence
                else f"영역: {area_label} · 담당: {assignee} · {assignee}님이 다 했대요"
            )
            items.append(
                {
                    "id": f"inbox-member-check-{t['task_id']}",
                    "kind": "member_check",
                    "severity": "warn",
                    "title": f"팀원 검증 확인 대기: {t['title']}",
                    "subtitle": subtitle,
                    "ref_id": t["task_id"],
                    "area_id": t["area_id"],
                    "area_name": area_label,
                    "created_at": t["updated_at"] or t["created_at"],
                    "meta": {
                        "milestone_id": t["milestone_id"],
                        "milestone_title": t["milestone_title"],
                        "affected_areas": [area_label] if area_label else [],
                        "task_id": t["task_id"],
                        "task_title": t["title"],
                        "pr_number": t["pr_number"],
                        "branch": t["branch"],
                    },
                }
            )

    # 6. check_task (finished work whose check is overdue, excluding member_check items)
    # Imported here because state_machine imports this module at load time.
    from .state_machine import TTL_VERIFYING_MS

    not_member_check_sql = f"AND NOT {member_check_cond}" if has_member_check else ""
    overdue_rows = conn.execute(
        f"""
        SELECT t.*,
               a.name AS area_name,
               {assignee_name_expr},
               ms.title AS milestone_title
        FROM tasks t
        LEFT JOIN areas a ON a.area_id = t.area_id
        LEFT JOIN members m ON m.peer_id = t.assignee_id
        {people_join}
        LEFT JOIN milestones ms ON ms.milestone_id = t.milestone_id
        WHERE t.status = 'verifying'
          {not_member_check_sql}
          AND COALESCE(t.lease_until, t.updated_at + {TTL_VERIFYING_MS}) <= {current_ms} {proj_filter_t}
        """,
        params,
    ).fetchall()
    for t in overdue_rows:
        if t["task_id"] in blocked_task_ids:
            continue
        area_label = t["area_name"] or t["area_id"]
        assignee = (t["assignee_name"] or "").strip() or "미배정"
        items.append(
            {
                "id": f"inbox-check-{t['task_id']}",
                "kind": "check_task",
                "severity": "warn",
                "title": f"검증 기다림: {t['title']}",
                "subtitle": (
                    f"영역: {area_label} · 담당: {assignee}"
                    " · 다른 에이전트의 검증이 필요합니다"
                ),
                "ref_id": t["task_id"],
                "area_id": t["area_id"],
                "area_name": area_label,
                "created_at": t["updated_at"] or t["created_at"],
                "meta": {
                    "milestone_id": t["milestone_id"],
                    "milestone_title": t["milestone_title"],
                    "affected_areas": [area_label] if area_label else [],
                    "task_id": t["task_id"],
                    "task_title": t["title"],
                    "pr_number": t["pr_number"],
                    "branch": t["branch"],
                },
            }
        )

    # 7. stalled_assignment (queued/requeued agent task on silent/never device for >= 60 min)
    task_cols = {
        r["name"] for r in conn.execute("PRAGMA table_info(tasks)").fetchall()
    }
    stalled_filters = [
        "t.status IN ('queued', 'requeued')",
        "t.assignee_id IS NOT NULL",
        "TRIM(t.assignee_id) != ''",
    ]
    if "assignee_kind" in task_cols:
        stalled_filters.append("COALESCE(t.assignee_kind, 'agent') != 'human'")
    if "assignee_person_id" in task_cols:
        stalled_filters.append(
            "(t.assignee_person_id IS NULL OR TRIM(t.assignee_person_id) = '')"
        )
    if "proposed_by_person_id" in task_cols and "approved_at" in task_cols:
        stalled_filters.append(
            "(t.proposed_by_person_id IS NULL OR t.approved_at IS NOT NULL)"
        )
    stalled_where = " AND ".join(stalled_filters)
    stalled_rows = conn.execute(
        f"""
        SELECT t.*,
               a.name AS area_name,
               m.display_name AS member_name,
               d.host_id AS assignee_device_host_id,
               d.display_name AS assignee_device_name,
               d.status AS assignee_device_status,
               d.last_seen_at AS assignee_device_last_seen_at,
               ms.title AS milestone_title,
               (
                   SELECT MAX(ta.at) FROM task_audit ta
                   WHERE ta.task_id = t.task_id
                     AND (
                         ta.event IN ('assigned', 'dispatched')
                         OR (
                             ta.event IN ('created', 'updated', 'transition')
                             AND json_extract(ta.detail, '$.assignee_id') IS NOT NULL
                             AND TRIM(CAST(json_extract(ta.detail, '$.assignee_id') AS TEXT)) != ''
                         )
                     )
               ) AS assigned_at_audit
        FROM tasks t
        LEFT JOIN areas a ON a.area_id = t.area_id
        LEFT JOIN members m ON m.peer_id = t.assignee_id
        LEFT JOIN devices d ON d.host_id = COALESCE(m.host_id, t.assignee_id)
        LEFT JOIN milestones ms ON ms.milestone_id = t.milestone_id
        WHERE {stalled_where} {proj_filter_t}
        """,
        params,
    ).fetchall()
    if stalled_rows:
        status_by_task = {
            r["task_id"]: r["status"]
            for r in conn.execute("SELECT task_id, status FROM tasks").fetchall()
        }
        seen_stalled_ids: set[str] = set()
        for t in stalled_rows:
            tid = t["task_id"]
            if (
                not tid
                or tid in blocked_task_ids
                or tid in seen_stalled_ids
                or t["assignee_device_host_id"] is None
            ):
                continue
            seen_stalled_ids.add(tid)
            pres = compute_device_presence(
                t["assignee_device_last_seen_at"],
                status=t["assignee_device_status"] or "",
                now=current_ms,
            )
            if pres["presence"] not in ("silent", "never"):
                continue
            deps = _parse_json(t["depends_on"], [])
            if isinstance(deps, list) and any(
                isinstance(dep_id, str)
                and dep_id.strip()
                and status_by_task.get(dep_id.strip()) not in DONE_PROGRESS_STATUSES
                for dep_id in deps
            ):
                continue
            assigned_at = (
                t["assigned_at_audit"]
                if t["assigned_at_audit"] is not None
                else (
                    t["updated_at"]
                    if t["updated_at"] is not None
                    else (t["created_at"] or 0)
                )
            )
            raw_last_seen = t["assignee_device_last_seen_at"]
            last_seen_eff = int(raw_last_seen) if raw_last_seen and int(raw_last_seen) > 0 else 0
            reference_ts = max(int(assigned_at or 0), last_seen_eff)
            if reference_ts <= 0:
                continue
            elapsed_ms = max(0, current_ms - reference_ts)
            if elapsed_ms < STALLED_ASSIGNMENT_MS:
                continue
            wait_minutes = elapsed_ms // 60_000
            assignee_id = t["assignee_id"] or ""
            assignee_name = (
                (t["member_name"] or "").strip()
                or (t["assignee_device_name"] or "").strip()
                or assignee_id
            )
            area_label = t["area_name"] or t["area_id"]
            title = t["title"] or ""
            items.append(
                {
                    "id": f"inbox-stalled-{tid}",
                    "kind": "stalled_assignment",
                    "severity": "warn",
                    "title": f"{assignee_name}에게 맡긴 할일이 시작되지 않았어요",
                    "subtitle": f"{title} · 영역: {area_label} · {wait_minutes}분째 대기",
                    "ref_id": tid,
                    "area_id": t["area_id"],
                    "area_name": area_label,
                    "created_at": reference_ts,
                    "task_id": tid,
                    "meta": {
                        "milestone_id": t["milestone_id"],
                        "milestone_title": t["milestone_title"],
                        "affected_areas": [area_label] if area_label else [],
                        "task_id": tid,
                        "task_title": title,
                        "assignee_id": assignee_id,
                        "assignee_name": assignee_name,
                        "device_presence": pres["presence"],
                        "wait_minutes": wait_minutes,
                        "pr_number": t["pr_number"],
                        "branch": t["branch"],
                    },
                }
            )

    # 8. no_progress (active non-human non-verifying non-blocked tasks past TEAMD_NO_PROGRESS_INBOX_MIN)
    no_progress_inbox_min = _env_minutes(
        "TEAMD_NO_PROGRESS_INBOX_MIN", DEFAULT_NO_PROGRESS_INBOX_MIN
    )
    has_last_progress_at = "last_progress_at" in task_cols
    np_filters = [
        "t.status IN ('dispatched', 'accepted', 'running')",
    ]
    if "assignee_kind" in task_cols:
        np_filters.append("COALESCE(t.assignee_kind, 'agent') != 'human'")
    if "assignee_person_id" in task_cols:
        np_filters.append(
            "(t.assignee_person_id IS NULL OR TRIM(t.assignee_person_id) = '')"
        )
    if "proposed_by_person_id" in task_cols and "approved_at" in task_cols:
        np_filters.append(
            "(t.proposed_by_person_id IS NULL OR t.approved_at IS NOT NULL)"
        )
    np_rows = conn.execute(
        f"""
        SELECT t.*,
               a.name AS area_name,
               {assignee_name_expr},
               ms.title AS milestone_title
        FROM tasks t
        LEFT JOIN areas a ON a.area_id = t.area_id
        LEFT JOIN members m ON m.peer_id = t.assignee_id
        {people_join}
        LEFT JOIN milestones ms ON ms.milestone_id = t.milestone_id
        WHERE {' AND '.join(np_filters)} {proj_filter_t}
        """,
        params,
    ).fetchall()
    for t in np_rows:
        tid = t["task_id"]
        if not tid or tid in blocked_task_ids:
            continue
        raw_lp = t["last_progress_at"] if has_last_progress_at else None
        anchor: int | None = None
        for candidate in (raw_lp, t["updated_at"], t["created_at"]):
            if candidate is not None and str(candidate).strip():
                val = int(candidate)
                if val > 0:
                    anchor = val
                    break
        if anchor is None:
            continue
        elapsed_ms = max(0, current_ms - anchor)
        mins = elapsed_ms // _PRESENCE_MIN_MS
        if mins < no_progress_inbox_min:
            continue
        area_label = t["area_name"] or t["area_id"]
        assignee = (t["assignee_name"] or "").strip() or (t["assignee_id"] or "미배정")
        items.append(
            {
                "id": f"inbox-no-progress-{tid}",
                "kind": "no_progress",
                "severity": "warn",
                "title": f"진행 소식 없음: {t['title']}",
                "subtitle": f"{assignee} · 영역: {area_label} · {mins}분째 소식 없음",
                "ref_id": tid,
                "area_id": t["area_id"],
                "area_name": area_label,
                "created_at": anchor,
                "task_id": tid,
                "meta": {
                    "milestone_id": t["milestone_id"],
                    "milestone_title": t["milestone_title"],
                    "affected_areas": [area_label] if area_label else [],
                    "task_id": tid,
                    "task_title": t["title"],
                    "assignee_id": t["assignee_id"],
                    "assignee_name": assignee,
                    "no_progress_minutes": mins,
                    "no_progress_reason": f"{mins}분째 소식 없음",
                    "last_progress_at": anchor,
                    "pr_number": t["pr_number"],
                    "branch": t["branch"],
                },
            }
        )

    items.sort(
        key=lambda x: (
            SEVERITY_RANK.get(x["severity"], 9),
            -(x["created_at"] or 0),
        )
    )
    return items


def compute_device_presence(
    last_seen_at: int | str | None,
    status: str = "active",
    now: int | None = None,
) -> dict[str, Any]:
    """Derive live device presence from registration ``status`` and ``last_seen_at``."""
    if status == "revoked":
        return {
            "presence": "revoked",
            "age_ms": None,
            "silent_minutes": None,
        }
    current_ms = now_ms() if now is None else int(now)
    if last_seen_at is None or (
        isinstance(last_seen_at, str) and not last_seen_at.strip()
    ):
        return {
            "presence": "never",
            "age_ms": None,
            "silent_minutes": None,
        }
    ts = int(last_seen_at)
    if ts <= 0:
        return {
            "presence": "never",
            "age_ms": None,
            "silent_minutes": None,
        }
    age_ms = max(0, current_ms - ts)
    if age_ms <= PRESENCE_ONLINE_MS:
        return {
            "presence": "online",
            "age_ms": age_ms,
            "silent_minutes": None,
        }
    if age_ms <= PRESENCE_SLOW_MS:
        return {
            "presence": "slow",
            "age_ms": age_ms,
            "silent_minutes": None,
        }
    return {
        "presence": "silent",
        "age_ms": age_ms,
        "silent_minutes": age_ms // _PRESENCE_MIN_MS,
    }


def list_devices(
    conn: sqlite3.Connection, now: int | None = None
) -> list[dict[str, Any]]:
    current_ms = now_ms() if now is None else int(now)
    dev_rows = conn.execute(
        "SELECT host_id, display_name, tailscale_ip, status, last_seen_at, created_at FROM devices ORDER BY created_at ASC"
    ).fetchall()

    active_placeholders = ",".join("?" for _ in ACTIVE_TASK_STATUSES)
    stuck_statuses = tuple(sorted(STUCK_ELIGIBLE_TASK_STATUSES))
    stuck_placeholders = ",".join("?" for _ in stuck_statuses)
    mem_rows = conn.execute(
        f"""
        SELECT
            m.peer_id,
            m.host_id,
            m.agent_id,
            m.display_name,
            m.role,
            m.skills,
            m.capacity,
            m.active,
            m.created_at,
            (
                SELECT COUNT(*)
                FROM tasks t
                WHERE t.assignee_id = m.peer_id
                  AND COALESCE(t.assignee_kind, 'agent') != 'human'
                  AND t.status IN ({active_placeholders})
            ) AS active_tasks,
            (
                SELECT COUNT(*)
                FROM tasks t
                WHERE t.assignee_id = m.peer_id
                  AND COALESCE(t.assignee_kind, 'agent') != 'human'
                  AND t.status IN ({stuck_placeholders})
            ) AS _stuck_eligible_tasks
        FROM members m
        ORDER BY m.created_at ASC
        """,
        (*ACTIVE_TASK_STATUSES, *stuck_statuses),
    ).fetchall()

    members_by_host: dict[str, list[dict[str, Any]]] = {}
    for mr in mem_rows:
        md = dict(mr)
        md["skills"] = _parse_json(md.get("skills"), [])
        md["active_tasks"] = int(md["active_tasks"])
        md["_stuck_eligible_tasks"] = int(md["_stuck_eligible_tasks"])
        members_by_host.setdefault(mr["host_id"], []).append(md)

    devices: list[dict[str, Any]] = []
    for dr in dev_rows:
        dd = dict(dr)
        pres = compute_device_presence(
            dd.get("last_seen_at"),
            status=dd.get("status") or "active",
            now=current_ms,
        )
        is_silent = pres["presence"] == "silent"
        mems: list[dict[str, Any]] = []
        for md in members_by_host.get(dr["host_id"], []):
            entry = dict(md)
            eligible = entry.pop("_stuck_eligible_tasks", 0)
            entry["quiet_tasks"] = eligible if is_silent else 0
            mems.append(entry)
        dd["presence"] = pres["presence"]
        dd["age_ms"] = pres["age_ms"]
        dd["silent_minutes"] = pres["silent_minutes"]
        dd["members"] = mems
        devices.append(dd)
    return devices


def unregister_device(
    conn: sqlite3.Connection,
    host_id: str,
    purge: bool = False,
) -> dict[str, Any]:
    """Revoke (or purge) a device and release its unstarted/in-progress agent tasks."""
    host_id = (host_id or "").strip()
    if not host_id:
        raise ValueError("host_id is required.")

    dev_cols = {
        r["name"] for r in conn.execute("PRAGMA table_info(devices)").fetchall()
    }
    has_person_col = "person_id" in dev_cols
    task_cols = {
        r["name"] for r in conn.execute("PRAGMA table_info(tasks)").fetchall()
    }
    has_assignee_kind = "assignee_kind" in task_cols
    ts = now_ms()

    with transaction(conn):
        if has_person_col:
            dev_row = conn.execute(
                "SELECT host_id, person_id FROM devices WHERE host_id = ?",
                (host_id,),
            ).fetchone()
            person_id = (dev_row["person_id"] or "").strip() if dev_row else ""
        else:
            dev_row = conn.execute(
                "SELECT host_id FROM devices WHERE host_id = ?",
                (host_id,),
            ).fetchone()
            person_id = ""
        if dev_row is None:
            raise LookupError(f"Device not found: {host_id}")

        human_guard = (
            "AND COALESCE(t.assignee_kind, 'agent') != 'human'"
            if has_assignee_kind
            else ""
        )
        rel_rows = conn.execute(
            f"""
            SELECT t.task_id, t.status, t.assignee_id
            FROM tasks t
            LEFT JOIN members m ON m.peer_id = t.assignee_id
            WHERE (t.assignee_id = ? OR m.host_id = ?)
              {human_guard}
              AND t.status IN ('queued', 'requeued', 'dispatched', 'accepted', 'running', 'blocked')
            """,
            (host_id, host_id),
        ).fetchall()
        for row in rel_rows:
            tid = row["task_id"]
            old_status = row["status"]
            prev_assignee = row["assignee_id"]
            keep_status = old_status in ("queued", "requeued", "blocked")
            next_status = old_status if keep_status else "queued"
            if keep_status:
                conn.execute(
                    """
                    UPDATE tasks
                    SET assignee_id = NULL, lease_until = NULL, updated_at = ?, version = version + 1
                    WHERE task_id = ?
                    """,
                    (ts, tid),
                )
            else:
                conn.execute(
                    """
                    UPDATE tasks
                    SET status = 'queued', assignee_id = NULL, lease_until = NULL,
                        fork_id = NULL, fork_id_host = NULL, fork_id_at = NULL,
                        target_head = CASE WHEN COALESCE(target_head_source, '') = 'human' THEN target_head ELSE NULL END,
                        target_head_source = CASE WHEN COALESCE(target_head_source, '') = 'human' THEN target_head_source ELSE NULL END,
                        target_head_host = CASE WHEN COALESCE(target_head_source, '') = 'human' THEN target_head_host ELSE NULL END,
                        target_head_at = CASE WHEN COALESCE(target_head_source, '') = 'human' THEN target_head_at ELSE NULL END,
                        target_head_stage = CASE WHEN COALESCE(target_head_source, '') = 'human' THEN target_head_stage ELSE NULL END,
                        updated_at = ?, version = version + 1
                    WHERE task_id = ?
                    """,
                    (ts, tid),
                )
            detail: dict[str, Any] = {
                "from": old_status,
                "to": next_status,
                "host_id": host_id,
            }
            if person_id:
                detail["person_id"] = person_id
            if prev_assignee:
                detail["previous_assignee_id"] = prev_assignee
            conn.execute(
                """
                INSERT INTO task_audit (task_id, at, actor, event, detail)
                VALUES (?, ?, 'teamd', 'computer_disconnected', ?)
                """,
                (tid, ts, json.dumps(detail, ensure_ascii=False)),
            )

        conn.execute(
            "UPDATE devices SET token_hash = '', status = 'revoked' WHERE host_id = ?",
            (host_id,),
        )
        conn.execute(
            "UPDATE members SET active = 0 WHERE host_id = ?",
            (host_id,),
        )

        purged = False
        if purge:
            conn.execute(
                """
                UPDATE tasks
                SET assignee_id = NULL, version = version + 1
                WHERE assignee_id IN (SELECT peer_id FROM members WHERE host_id = ?)
                """,
                (host_id,),
            )
            conn.execute(
                """
                UPDATE tasks
                SET verifier_id = NULL, version = version + 1
                WHERE verifier_id IN (SELECT peer_id FROM members WHERE host_id = ?)
                """,
                (host_id,),
            )
            conn.execute(
                "UPDATE areas SET owner_host_id = NULL WHERE owner_host_id = ?",
                (host_id,),
            )
            conn.execute("DELETE FROM members WHERE host_id = ?", (host_id,))
            try:
                conn.execute("SAVEPOINT purge_device_sp")
                conn.execute("DELETE FROM devices WHERE host_id = ?", (host_id,))
                conn.execute("RELEASE SAVEPOINT purge_device_sp")
                purged = True
            except sqlite3.IntegrityError:
                conn.execute("ROLLBACK TO SAVEPOINT purge_device_sp")
                conn.execute("RELEASE SAVEPOINT purge_device_sp")
                purged = False

    return {
        "ok": True,
        "host_id": host_id,
        "purged": purged,
        "status": "deleted" if purged else "revoked",
    }


def hash_idempotency_payload(payload: dict[str, Any]) -> str:
    """Compute a deterministic SHA-256 hex digest for an idempotent request payload."""
    clean = {k: v for k, v in payload.items() if k != "idempotency_key"}
    encoded = json.dumps(
        clean, sort_keys=True, separators=(",", ":"), ensure_ascii=False
    ).encode("utf-8")
    return hashlib.sha256(encoded).hexdigest()


def get_idempotency_record(
    conn: sqlite3.Connection, scope: str, key: str
) -> dict[str, Any] | None:
    row = conn.execute(
        """
        SELECT scope, key, request_hash, status_code, response_json, created_at
        FROM idempotency_keys
        WHERE scope = ? AND key = ?
        """,
        (scope, key),
    ).fetchone()
    if row is None:
        return None
    return dict(row)


def store_idempotency_record(
    conn: sqlite3.Connection,
    scope: str,
    key: str,
    request_hash: str,
    status_code: int,
    response_obj: Any,
    created_at: int | None = None,
) -> None:
    ts = now_ms() if created_at is None else int(created_at)
    resp_json = json.dumps(response_obj, ensure_ascii=False)
    conn.execute(
        """
        INSERT INTO idempotency_keys (
            scope, key, request_hash, status_code, response_json, created_at
        ) VALUES (?, ?, ?, ?, ?, ?)
        """,
        (scope, key, request_hash, int(status_code), resp_json, ts),
    )


def get_overview(
    conn: sqlite3.Connection,
    project_id: str | None = None,
    milestone_id: str | None = None,
    now: int | None = None,
) -> dict[str, Any]:
    current_ms = now_ms() if now is None else int(now)
    projects = list_projects(conn)
    milestones = list_milestones(conn, project_id=project_id)
    tasks = list_tasks(
        conn, project_id=project_id, milestone_id=milestone_id, now=current_ms
    )
    areas = list_areas(conn, project_id=project_id)
    inbox = list_inbox(conn, project_id=project_id)
    devices = list_devices(conn, now=current_ms)

    if project_id is None:
        active_project_ids = {p["project_id"] for p in projects}
        milestones = [m for m in milestones if m["project_id"] in active_project_ids]
        tasks = [t for t in tasks if t["project_id"] in active_project_ids]
        areas = [a for a in areas if a["project_id"] in active_project_ids]
        inbox = [
            i
            for i in inbox
            if i.get("project_id") is None or i["project_id"] in active_project_ids
        ]

    countable_tasks = [t for t in tasks if _counts_toward_progress(t)]
    total_tasks = len(countable_tasks)
    done_tasks = sum(
        1 for t in countable_tasks if t["status"] in DONE_PROGRESS_STATUSES
    )
    blocked_tasks = sum(1 for t in countable_tasks if t["status"] == "blocked")
    active_tasks = sum(
        1 for t in countable_tasks if t["status"] in ACTIVE_TASK_STATUSES
    )
    live_working_tasks = sum(
        1
        for t in countable_tasks
        if t["status"] in ("running", "verifying")
        and not t.get("device_silent")
        and (
            (t.get("lease_until") is not None and int(t["lease_until"]) > current_ms)
            or is_fresh_liveness_ts(t.get("last_heartbeat"), current_ms)
            or is_fresh_liveness_ts(t.get("updated_at"), current_ms)
        )
    )
    stuck_tasks = [
        {
            "task_id": t.get("task_id"),
            "project_id": t.get("project_id"),
            "milestone_id": t.get("milestone_id"),
            "title": t.get("title"),
            "status": t.get("status"),
            "assignee_id": t.get("assignee_id"),
            "assignee_name": t.get("assignee_name"),
            "assignee_host": t.get("assignee_host"),
            "device_presence": t.get("device_presence"),
            "device_silent": bool(t.get("device_silent")),
            "device_silent_minutes": t.get("device_silent_minutes"),
            "maybe_stuck": bool(t.get("maybe_stuck")),
            "stuck_reason": t.get("stuck_reason"),
        }
        for t in countable_tasks
        if not is_human_assignee(t) and t.get("maybe_stuck")
    ]
    stuck_task_count = len(stuck_tasks)
    verified_tasks = sum(1 for t in countable_tasks if t["status"] == "verified")
    pct = round((done_tasks / total_tasks) * 100) if total_tasks > 0 else 0

    status_counts: dict[str, int] = {}
    for t in tasks:
        st = t["status"]
        status_counts[st] = status_counts.get(st, 0) + 1

    at_risk_milestones = sum(1 for m in milestones if m["health"] == "at_risk")
    late_milestones = sum(1 for m in milestones if m["health"] == "late")
    drift_areas = sum(
        1 for a in areas if a["branch_state"] == "drift_warn" or a["area_violation"]
    )
    unapproved_areas = sum(1 for a in areas if a["approved_by"] is None)

    inbox_counts = {
        "total": len(inbox),
        "area_approval": sum(1 for i in inbox if i["kind"] == "area_approval"),
        "thread": sum(1 for i in inbox if i["kind"] == "thread"),
        "blocked_task": sum(1 for i in inbox if i["kind"] == "blocked_task"),
        "merge_pr": sum(1 for i in inbox if i["kind"] == "merge_pr"),
        "check_task": sum(1 for i in inbox if i["kind"] == "check_task"),
        "member_check": sum(1 for i in inbox if i["kind"] == "member_check"),
        "no_progress": sum(1 for i in inbox if i["kind"] == "no_progress"),
        "stalled_assignment": sum(
            1 for i in inbox if i["kind"] == "stalled_assignment"
        ),
    }

    live_devices = [d for d in devices if d.get("status") != "revoked"]
    online_devices = sum(1 for d in live_devices if d["presence"] == "online")
    slow_devices = sum(1 for d in live_devices if d["presence"] == "slow")
    silent_devices = sum(1 for d in live_devices if d["presence"] == "silent")
    never_devices = sum(1 for d in live_devices if d["presence"] == "never")
    total_devices = len(live_devices)

    kpi = {
        "total_tasks": total_tasks,
        "done_tasks": done_tasks,
        "done": done_tasks,
        "total": total_tasks,
        "pct": pct,
        "at_risk_milestones": at_risk_milestones,
        "at_risk": at_risk_milestones,
        "late_milestones": late_milestones,
        "inbox_count": len(inbox),
        "drift_areas": drift_areas,
        "drift_count": drift_areas,
        "blocked_tasks": blocked_tasks,
        "active_tasks": active_tasks,
        "live_working_tasks": live_working_tasks,
        "stuck_tasks": stuck_task_count,
        "quiet_tasks": stuck_task_count,
        "verified_tasks": verified_tasks,
        "unapproved_areas": unapproved_areas,
        "online_devices": online_devices,
        "slow_devices": slow_devices,
        "silent_devices": silent_devices,
        "never_devices": never_devices,
        "total_devices": total_devices,
    }

    thread_cols = {
        r["name"] for r in conn.execute("PRAGMA table_info(threads)").fetchall()
    }
    if "waiting_on" in thread_cols:
        if project_id:
            external_waiting_threads = int(
                conn.execute(
                    "SELECT COUNT(*) FROM threads WHERE status NOT IN ('resolved', 'deferred') AND waiting_on = 'external' AND project_id = ?",
                    (project_id,),
                ).fetchone()[0]
            )
        else:
            external_waiting_threads = int(
                conn.execute(
                    "SELECT COUNT(*) FROM threads WHERE status NOT IN ('resolved', 'deferred') AND waiting_on = 'external'"
                ).fetchone()[0]
            )
    else:
        external_waiting_threads = 0

    return {
        "filters": {"project_id": project_id, "milestone_id": milestone_id},
        "kpi": kpi,
        "inbox_counts": inbox_counts,
        "counts": {
            "external_waiting_threads": external_waiting_threads,
            "stuck_tasks": stuck_task_count,
            "quiet_tasks": stuck_task_count,
        },
        "stuck_tasks": stuck_tasks,
        "task_counts_by_status": status_counts,
        "projects": projects,
        "milestones": [
            {
                "milestone_id": m["milestone_id"],
                "project_id": m["project_id"],
                "title": m["title"],
                "status": m["status"],
                "start_at": m.get("start_at"),
                "due_at": m["due_at"],
                "sort_order": int(m.get("sort_order") or 0),
                "pct": m["pct"],
                "done_count": m["done_count"],
                "total_count": m["total_count"],
                "health": m["health"],
                "health_reasons": list(m["health_reasons"]),
                "days_left": m["days_left"],
                "days_overdue": m["days_overdue"],
                "due_changes": list(m.get("due_changes") or []),
                "first_due_at": m.get("first_due_at"),
            }
            for m in milestones
        ],
    }


def get_team_flow(
    conn: sqlite3.Connection,
    project_id: str | None = None,
    days: int = 14,
    tz_offset_min: int = 540,
    now: int | None = None,
) -> dict[str, Any]:
    """Compute daily cumulative task flow (total/done) and last-7-day counts."""
    from .flow import get_team_flow as _get_team_flow

    return _get_team_flow(
        conn,
        project_id=project_id,
        days=days,
        tz_offset_min=tz_offset_min,
        now=now,
    )
