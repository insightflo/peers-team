//! Time-series team flow aggregation (`GET /api/team/flow`).
//!
//! Reconstructs daily countable `total` and `done` series from `tasks` and
//! `task_audit` in two SQL queries (one for tasks, one streaming query for
//! `task_audit` ordered by `at, seq`) and an O(tasks + audits + days)
//! difference-array sweep.

use std::borrow::Cow;

use serde::Deserialize;

use super::*;

pub const FLOW_DEFAULT_DAYS: i64 = 14;
pub const FLOW_MIN_DAYS: i64 = 1;
pub const FLOW_MAX_DAYS: i64 = 90;
pub const FLOW_DEFAULT_TZ_OFFSET_MIN: i64 = 540; // KST (UTC+9)
pub const FLOW_MIN_TZ_OFFSET_MIN: i64 = -840; // UTC-14
pub const FLOW_MAX_TZ_OFFSET_MIN: i64 = 840; // UTC+14

const MS_PER_MIN: i64 = 60_000;
const MS_PER_DAY: i64 = 86_400_000;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum FlowStatus {
    Open,
    Done,
    Cancelled,
}

impl FlowStatus {
    fn from_status(status: &str) -> Self {
        if status == "cancelled" {
            Self::Cancelled
        } else if PROGRESS_DONE_STATUSES.contains(&status) {
            Self::Done
        } else {
            Self::Open
        }
    }

    fn counts(self) -> (bool, bool) {
        match self {
            Self::Open => (true, false),
            Self::Done => (true, true),
            Self::Cancelled => (false, false),
        }
    }
}

#[derive(Deserialize)]
struct AuditDetailTo<'a> {
    #[serde(borrow, default)]
    to: Option<Cow<'a, str>>,
}

/// Convert UTC epoch milliseconds to a day index in the caller's timezone.
/// Uses Euclidean division so timestamps before 1970-01-01 still floor cleanly.
fn local_day_index(ts_ms: i64, tz_offset_min: i64) -> i64 {
    ts_ms
        .saturating_add(tz_offset_min.saturating_mul(MS_PER_MIN))
        .div_euclid(MS_PER_DAY)
}

/// Howard Hinnant's `civil_from_days`: convert days since 1970-01-01 to `(year, month, day)`.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (y, m as u32, d as u32)
}

fn format_day_index(day_idx: i64) -> String {
    let (y, m, d) = civil_from_days(day_idx);
    format!("{y:04}-{m:02}-{d:02}")
}

fn add_delta(arr: &mut [i64], start_idx: i64, day_idx: i64, delta: i64) {
    if delta == 0 {
        return;
    }
    let idx = if day_idx <= start_idx {
        0
    } else {
        let offset = (day_idx - start_idx) as usize;
        if offset >= arr.len() - 1 {
            return;
        }
        offset
    };
    arr[idx] += delta;
}

struct TaskFlowState {
    entry_ts: i64,
    entry_day: i64,
    updated_at: i64,
    target_status: FlowStatus,
    cur_status: FlowStatus,
    entered: bool,
    last_event_at: Option<i64>,
    last_done_entry_day: Option<i64>,
}

impl TaskFlowState {
    fn flush_entry(
        &mut self,
        start_idx: i64,
        total_delta: &mut [i64],
        done_delta: &mut [i64],
    ) {
        if self.entered {
            return;
        }
        let (in_total, in_done) = self.cur_status.counts();
        if in_total {
            add_delta(total_delta, start_idx, self.entry_day, 1);
        }
        if in_done {
            add_delta(done_delta, start_idx, self.entry_day, 1);
            self.last_done_entry_day = Some(self.entry_day);
        }
        self.entered = true;
    }

    fn apply_event(
        &mut self,
        event_at: i64,
        to_status: FlowStatus,
        tz_offset_min: i64,
        start_idx: i64,
        today_idx: i64,
        total_delta: &mut [i64],
        done_delta: &mut [i64],
    ) {
        // Transitions that happened before a member proposal was approved update its
        // initial state at `approved_at` without emitting pre-approval counts.
        if event_at < self.entry_ts {
            self.cur_status = to_status;
            self.last_event_at = Some(event_at);
            return;
        }

        self.flush_entry(start_idx, total_delta, done_delta);

        let event_day = local_day_index(event_at, tz_offset_min).clamp(self.entry_day, today_idx);
        let (prev_total, prev_done) = self.cur_status.counts();
        let (next_total, next_done) = to_status.counts();

        add_delta(
            total_delta,
            start_idx,
            event_day,
            (next_total as i64) - (prev_total as i64),
        );
        add_delta(
            done_delta,
            start_idx,
            event_day,
            (next_done as i64) - (prev_done as i64),
        );

        if !prev_done && next_done {
            self.last_done_entry_day = Some(event_day);
        } else if prev_done && !next_done {
            self.last_done_entry_day = None;
        }

        self.cur_status = to_status;
        self.last_event_at = Some(event_at);
    }

    fn finalize(
        &mut self,
        tz_offset_min: i64,
        start_idx: i64,
        today_idx: i64,
        last7_start_idx: i64,
        total_delta: &mut [i64],
        done_delta: &mut [i64],
        last7_created: &mut i64,
        last7_done: &mut i64,
    ) {
        self.flush_entry(start_idx, total_delta, done_delta);

        let (cur_total, cur_done) = self.cur_status.counts();
        let (target_total, target_done) = self.target_status.counts();

        // Reconcile against current DB status when a task has no audit entry for its
        // final state (e.g. created directly as done/cancelled or updated out-of-band).
        if cur_total != target_total || cur_done != target_done {
            let reconcile_ts = self
                .updated_at
                .max(self.last_event_at.unwrap_or(self.entry_ts))
                .max(self.entry_ts);
            let reconcile_day =
                local_day_index(reconcile_ts, tz_offset_min).clamp(self.entry_day, today_idx);

            add_delta(
                total_delta,
                start_idx,
                reconcile_day,
                (target_total as i64) - (cur_total as i64),
            );
            add_delta(
                done_delta,
                start_idx,
                reconcile_day,
                (target_done as i64) - (cur_done as i64),
            );

            if !cur_done && target_done {
                self.last_done_entry_day = Some(reconcile_day);
            } else if cur_done && !target_done {
                self.last_done_entry_day = None;
            }
            self.cur_status = self.target_status;
        }

        if target_total && self.entry_day >= last7_start_idx && self.entry_day <= today_idx {
            *last7_created += 1;
        }
        if target_done {
            if let Some(d) = self.last_done_entry_day {
                if d >= last7_start_idx && d <= today_idx {
                    *last7_done += 1;
                }
            }
        }
    }
}

fn empty_flow_response(start_idx: i64, days_count: usize) -> Value {
    let days: Vec<Value> = (0..days_count)
        .map(|i| {
            json!({
                "date": format_day_index(start_idx + i as i64),
                "total": 0,
                "done": 0,
            })
        })
        .collect();
    json!({
        "days": days,
        "last7": {
            "done": 0,
            "created": 0,
        },
    })
}

/// Compute daily team task flow (`total` and `done`) plus `last7` summary counts.
///
/// Scoping matches `get_overview`:
/// - When `project_id` is empty/`None`, archived projects (`status = 'archived'`) are excluded.
/// - When `project_id` is explicitly provided, that project is included even if archived.
/// - Unapproved member proposals (`proposed_by_person_id` non-empty and `approved_at IS NULL`)
///   are always excluded; approved proposals enter on their `approved_at` day.
/// - Non-proposal tasks enter on their `created_at` day.
/// - Cancelled tasks are subtracted from `total` (and `done` if previously done) starting on
///   their cancel day; reopened tasks are subtracted from `done` starting on their reopen day.
/// - When `allowed_projects` is `Some(set)`, only tasks in `set` are included. If
///   `allowed_projects` is `None` and `person_id` is non-empty, allowed projects are resolved
///   via `person_allowed_projects`.
/// - `days` is clamped to `1..=90` (default `14`), `tz_offset_min` to `-840..=840` (default `540`).
///
/// `last7` semantics (7 calendar days ending today in caller's timezone):
/// - `last7.created`: countable (approved, non-cancelled) tasks whose entry day (`approved_at`
///   for member proposals, `created_at` otherwise) falls in `[today - 6, today]`.
/// - `last7.done`: countable, currently done (`done`/`human_closed`) tasks whose latest entry
///   into the done set (transition into `done`/`human_closed`, or approval/reconciliation day
///   when already done without an earlier transition) falls in `[today - 6, today]`.
///   A task done 3 days ago, reopened yesterday, and redone today counts as `1` (not `2`),
///   and a task reopened and still open counts as `0`.
///
/// Invariant: `days.last()` matches `get_overview`'s `kpi.total` and `kpi.done` for the same
/// project/archive/proposal filter.
pub fn get_team_flow(
    conn: &Connection,
    project_id: Option<&str>,
    days: Option<i64>,
    tz_offset_min: Option<i64>,
    allowed_projects: Option<&HashSet<String>>,
    person_id: Option<&str>,
) -> Result<Value, DbError> {
    get_team_flow_at(
        conn,
        project_id,
        days,
        tz_offset_min,
        allowed_projects,
        person_id,
        now_ms(),
    )
}

/// Same as [`get_team_flow`] evaluated at an explicit UTC epoch millisecond timestamp `now`.
pub fn get_team_flow_at(
    conn: &Connection,
    project_id: Option<&str>,
    days: Option<i64>,
    tz_offset_min: Option<i64>,
    allowed_projects: Option<&HashSet<String>>,
    person_id: Option<&str>,
    now: i64,
) -> Result<Value, DbError> {
    let days_count = days
        .unwrap_or(FLOW_DEFAULT_DAYS)
        .clamp(FLOW_MIN_DAYS, FLOW_MAX_DAYS) as usize;
    let tz_min = tz_offset_min
        .unwrap_or(FLOW_DEFAULT_TZ_OFFSET_MIN)
        .clamp(FLOW_MIN_TZ_OFFSET_MIN, FLOW_MAX_TZ_OFFSET_MIN);

    let today_idx = local_day_index(now, tz_min);
    let start_idx = today_idx - (days_count as i64 - 1);
    let last7_start_idx = today_idx - 6;

    let eff_project_id = project_id.map(str::trim).filter(|s| !s.is_empty());

    let resolved_allowed: Option<HashSet<String>> = match allowed_projects {
        Some(_) => None,
        None => match person_id.map(str::trim).filter(|s| !s.is_empty()) {
            Some(pid) => Some(person_allowed_projects(conn, pid)?.into_iter().collect()),
            None => None,
        },
    };
    let effective_allowed = allowed_projects.or(resolved_allowed.as_ref());

    if let Some(allowed) = effective_allowed {
        if allowed.is_empty() {
            return Ok(empty_flow_response(start_idx, days_count));
        }
        if let Some(pid) = eff_project_id {
            if !allowed.contains(pid) {
                return Ok(empty_flow_response(start_idx, days_count));
            }
        }
    }

    // Query 1: load candidate tasks (excluding archived projects when project_id is empty,
    // and excluding unapproved member proposals).
    let (tasks_sql, tasks_params): (&str, Vec<SqlValue>) = match eff_project_id {
        Some(pid) => (
            "SELECT t.task_id, t.project_id, t.status, t.created_at, t.updated_at,
                    t.proposed_by_person_id, t.approved_at
             FROM tasks t
             WHERE t.project_id = ?1
               AND NOT (
                   t.proposed_by_person_id IS NOT NULL
                   AND t.proposed_by_person_id != ''
                   AND t.approved_at IS NULL
               )",
            vec![SqlValue::Text(pid.to_string())],
        ),
        None => (
            "SELECT t.task_id, t.project_id, t.status, t.created_at, t.updated_at,
                    t.proposed_by_person_id, t.approved_at
             FROM tasks t
             INNER JOIN projects p ON p.project_id = t.project_id
             WHERE p.status != 'archived'
               AND NOT (
                   t.proposed_by_person_id IS NOT NULL
                   AND t.proposed_by_person_id != ''
                   AND t.approved_at IS NULL
               )",
            Vec::new(),
        ),
    };

    let mut states: Vec<TaskFlowState> = Vec::new();
    let mut task_index: HashMap<String, usize> = HashMap::new();
    {
        let mut stmt = conn.prepare(tasks_sql)?;
        let mut rows = stmt.query(params_from_iter(tasks_params.iter()))?;
        while let Some(row) = rows.next()? {
            let pid: String = row.get(1)?;
            if let Some(allowed) = effective_allowed {
                if !allowed.contains(&pid) {
                    continue;
                }
            }

            let task_id: String = row.get(0)?;
            let status: String = row.get(2)?;
            let created_at: i64 = row.get(3)?;
            let updated_at: i64 = row.get(4)?;
            let proposed_by: Option<String> = row.get(5)?;
            let approved_at: Option<i64> = row.get(6)?;

            let is_proposed = proposed_by.as_deref().is_some_and(|s| !s.is_empty());
            if is_proposed && approved_at.is_none() {
                continue;
            }
            let entry_ts = if is_proposed {
                approved_at.unwrap_or(created_at)
            } else {
                created_at
            };
            let entry_day = local_day_index(entry_ts, tz_min).min(today_idx);

            let idx = states.len();
            task_index.insert(task_id, idx);
            states.push(TaskFlowState {
                entry_ts,
                entry_day,
                updated_at,
                target_status: FlowStatus::from_status(&status),
                // Initial state at entry defaults to Open; pre-entry audits or final
                // reconciliation will move it to Done or Cancelled if needed.
                cur_status: FlowStatus::Open,
                entered: false,
                last_event_at: None,
                last_done_entry_day: None,
            });
        }
    }

    if states.is_empty() {
        return Ok(empty_flow_response(start_idx, days_count));
    }

    let mut total_delta = vec![0i64; days_count + 1];
    let mut done_delta = vec![0i64; days_count + 1];

    // Query 2: stream all matching task_audit rows ordered chronologically (at, seq).
    let (audit_sql, audit_params): (&str, Vec<SqlValue>) = match eff_project_id {
        Some(pid) => (
            "SELECT a.task_id, a.at, a.detail
             FROM task_audit a
             INNER JOIN tasks t ON t.task_id = a.task_id
             WHERE t.project_id = ?1
               AND a.detail IS NOT NULL
               AND a.detail LIKE '%\"to\"%'
               AND NOT (
                   t.proposed_by_person_id IS NOT NULL
                   AND t.proposed_by_person_id != ''
                   AND t.approved_at IS NULL
               )
             ORDER BY a.at ASC, a.seq ASC",
            vec![SqlValue::Text(pid.to_string())],
        ),
        None => (
            "SELECT a.task_id, a.at, a.detail
             FROM task_audit a
             INNER JOIN tasks t ON t.task_id = a.task_id
             INNER JOIN projects p ON p.project_id = t.project_id
             WHERE p.status != 'archived'
               AND a.detail IS NOT NULL
               AND a.detail LIKE '%\"to\"%'
               AND NOT (
                   t.proposed_by_person_id IS NOT NULL
                   AND t.proposed_by_person_id != ''
                   AND t.approved_at IS NULL
               )
             ORDER BY a.at ASC, a.seq ASC",
            Vec::new(),
        ),
    };

    {
        let mut stmt = conn.prepare(audit_sql)?;
        let mut rows = stmt.query(params_from_iter(audit_params.iter()))?;
        while let Some(row) = rows.next()? {
            let Ok(task_id) = row.get_ref(0)?.as_str() else {
                continue;
            };
            let Some(&idx) = task_index.get(task_id) else {
                continue;
            };
            let Ok(detail) = row.get_ref(2)?.as_str() else {
                continue;
            };
            let Ok(parsed) = serde_json::from_str::<AuditDetailTo<'_>>(detail) else {
                continue;
            };
            let Some(to) = parsed.to.as_deref() else {
                continue;
            };
            let event_at: i64 = row.get(1)?;
            let to_status = FlowStatus::from_status(to);
            states[idx].apply_event(
                event_at,
                to_status,
                tz_min,
                start_idx,
                today_idx,
                &mut total_delta,
                &mut done_delta,
            );
        }
    }

    let mut last7_created = 0i64;
    let mut last7_done = 0i64;
    for state in &mut states {
        state.finalize(
            tz_min,
            start_idx,
            today_idx,
            last7_start_idx,
            &mut total_delta,
            &mut done_delta,
            &mut last7_created,
            &mut last7_done,
        );
    }

    let mut days_out = Vec::with_capacity(days_count);
    let mut running_total = 0i64;
    let mut running_done = 0i64;
    for i in 0..days_count {
        running_total += total_delta[i];
        running_done += done_delta[i];
        days_out.push(json!({
            "date": format_day_index(start_idx + i as i64),
            "total": running_total,
            "done": running_done,
        }));
    }

    Ok(json!({
        "days": days_out,
        "last7": {
            "done": last7_done,
            "created": last7_created,
        },
    }))
}
