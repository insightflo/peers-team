//! Shared helpers for surfacing verdict rejection/rework feedback in timelines
//! and member `next_task`, plus conservative owner-reply auto-unblocking.

use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use std::fs;
use std::path::Path;
use teamd_core::db;

/// Maximum evidence payload file size read when enriching timeline/next_task responses.
const MAX_EVIDENCE_PAYLOAD_BYTES: u64 = 1_048_576;

/// Neutral label returned in member `next_task` for rework-needed tasks.
pub(crate) const REWORK_ACTION_LABEL: &str = "고쳐서 다시 제출";

/// Exact continue/proceed phrases allowed to auto-unblock a task blocked by `decision=fail`.
/// Keep this strictly unambiguous to prevent accidental unblocks on negated remarks.
const CONTINUE_REPLY_PHRASES: &[&str] = &[
    "계속",
    "계속해",
    "계속 진행",
    "계속하세요",
    "진행",
    "진행해",
    "진행하세요",
    "재개",
    "continue",
    "proceed",
    "resume",
];

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ReworkFeedback {
    pub(crate) evidence_id: String,
    pub(crate) decision: String,
    pub(crate) reason: Option<String>,
    pub(crate) findings: Vec<Value>,
}

fn non_empty_trimmed(val: Option<&Value>) -> Option<String> {
    val.and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
}

fn non_empty_findings(val: Option<&Value>) -> Vec<Value> {
    val.and_then(Value::as_array)
        .filter(|arr| !arr.is_empty())
        .cloned()
        .unwrap_or_default()
}

fn read_payload_feedback(evidence_dir: &Path, payload_path: &str) -> (Option<String>, Vec<Value>) {
    let trimmed = payload_path.trim();
    if trimmed.is_empty() {
        return (None, Vec::new());
    }
    let Ok(canon_dir) = fs::canonicalize(evidence_dir) else {
        return (None, Vec::new());
    };
    let Ok(canon_path) = fs::canonicalize(trimmed) else {
        return (None, Vec::new());
    };
    if !canon_path.starts_with(&canon_dir) || !canon_path.is_file() {
        return (None, Vec::new());
    }
    let Ok(meta) = fs::metadata(&canon_path) else {
        return (None, Vec::new());
    };
    if meta.len() > MAX_EVIDENCE_PAYLOAD_BYTES {
        return (None, Vec::new());
    }
    let Ok(raw) = fs::read_to_string(&canon_path) else {
        return (None, Vec::new());
    };
    let Ok(payload) = serde_json::from_str::<Value>(&raw) else {
        return (None, Vec::new());
    };
    let verdict = payload.get("verdict").filter(|v| v.is_object());
    let reason = non_empty_trimmed(verdict.and_then(|v| v.get("reason")))
        .or_else(|| non_empty_trimmed(payload.get("reason")));
    let mut findings = non_empty_findings(verdict.and_then(|v| v.get("findings")));
    if findings.is_empty() {
        findings = non_empty_findings(payload.get("findings"));
    }
    (reason, findings)
}

fn parse_thread_comment_feedback(body: &str) -> (Option<String>, Vec<Value>) {
    let mut text = body.trim();
    if text.is_empty() || text == "Automated verification triggered human review." {
        return (None, Vec::new());
    }
    if let Some(rest) = text.strip_prefix("재작업 ") {
        if let Some((head, tail)) = rest.split_once('\n') {
            if head.contains("회 도달로 차단됨") {
                text = tail.trim();
            }
        }
    }
    if let Some(rest) = text.strip_prefix("증거 검증 거부(") {
        if let Some((_, tail)) = rest.split_once(").") {
            let trimmed_tail = tail.trim();
            if !trimmed_tail.is_empty()
                && trimmed_tail != "Automated verification triggered human review."
            {
                text = trimmed_tail;
            }
        }
    }
    if text.is_empty() || text == "Automated verification triggered human review." {
        return (None, Vec::new());
    }
    let parse_findings_str = |raw: &str| -> Vec<Value> {
        raw.split("; ")
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| Value::String(s.to_string()))
            .collect()
    };
    if let Some((prefix, suffix)) = text.split_once("\nFindings: ") {
        let reason = Some(prefix.trim())
            .filter(|s| !s.is_empty())
            .map(String::from);
        let findings = parse_findings_str(suffix);
        return (reason, findings);
    }
    if let Some(suffix) = text.strip_prefix("Findings: ") {
        return (None, parse_findings_str(suffix));
    }
    (Some(text.to_string()), Vec::new())
}

fn lookup_auto_thread_comment(
    conn: &Connection,
    task_id: &str,
    evidence_id: &str,
) -> Option<String> {
    conn.query_row(
        "SELECT tc.body
         FROM thread_comments tc
         JOIN threads th ON th.thread_id = tc.thread_id
         WHERE th.task_id = ?1
           AND tc.evidence_ref = ?2
           AND tc.author = 'teamd'
         ORDER BY tc.created_at DESC, tc.comment_id DESC
         LIMIT 1",
        params![task_id, evidence_id],
        |r| r.get::<_, String>(0),
    )
    .optional()
    .ok()
    .flatten()
}

/// Extract `(reason, findings)` for a single evidence record scoped to `task_id`.
/// Reads the canonicalized JSON payload inside `evidence_dir` first, falling back
/// to the auto-thread comment linked to the same `(task_id, evidence_id)`.
pub(crate) fn extract_evidence_feedback(
    conn: &Connection,
    evidence_dir: &Path,
    task_id: &str,
    evidence_id: &str,
    payload_path: Option<&str>,
) -> (Option<String>, Vec<Value>) {
    let (mut reason, mut findings) = match payload_path {
        Some(path) => read_payload_feedback(evidence_dir, path),
        None => (None, Vec::new()),
    };
    if reason.is_none() || findings.is_empty() {
        if let Some(body) = lookup_auto_thread_comment(conn, task_id, evidence_id) {
            let (fallback_reason, fallback_findings) = parse_thread_comment_feedback(&body);
            if reason.is_none() {
                reason = fallback_reason;
            }
            if findings.is_empty() {
                findings = fallback_findings;
            }
        }
    }
    (reason, findings)
}

fn evidence_payload_path_for_task(
    conn: &Connection,
    task_id: &str,
    evidence_id: &str,
) -> Option<String> {
    conn.query_row(
        "SELECT payload_path FROM evidence WHERE evidence_id = ?1 AND task_id = ?2 LIMIT 1",
        params![evidence_id, task_id],
        |r| r.get::<_, String>(0),
    )
    .optional()
    .ok()
    .flatten()
}

fn load_rework_feedback(
    conn: &Connection,
    evidence_dir: &Path,
    task_id: &str,
    evidence_id: &str,
    decision: &str,
) -> ReworkFeedback {
    let payload_path = evidence_payload_path_for_task(conn, task_id, evidence_id);
    let (reason, findings) = extract_evidence_feedback(
        conn,
        evidence_dir,
        task_id,
        evidence_id,
        payload_path.as_deref(),
    );
    ReworkFeedback {
        evidence_id: evidence_id.to_string(),
        decision: decision.to_string(),
        reason,
        findings,
    }
}

/// Attach `reason` and `findings` to an evidence JSON object without overwriting existing values.
pub(crate) fn enrich_evidence_entry(
    conn: &Connection,
    evidence_dir: &Path,
    task_id: &str,
    mut ev: Value,
) -> Value {
    let Some(evidence_id) = non_empty_trimmed(ev.get("evidence_id")) else {
        return ev;
    };
    let payload_path = non_empty_trimmed(ev.get("payload_path"))
        .or_else(|| evidence_payload_path_for_task(conn, task_id, &evidence_id));
    let (reason, findings) = extract_evidence_feedback(
        conn,
        evidence_dir,
        task_id,
        &evidence_id,
        payload_path.as_deref(),
    );
    if let Some(obj) = ev.as_object_mut() {
        if non_empty_trimmed(obj.get("reason")).is_none() {
            if let Some(r) = reason {
                obj.insert("reason".into(), Value::String(r));
            }
        }
        if non_empty_findings(obj.get("findings")).is_empty() && !findings.is_empty() {
            obj.insert("findings".into(), Value::Array(findings));
        }
    }
    ev
}

/// Attach verdict `reason` and `findings` to `evidence_blocked` / `rework` / `evidence_rejected`
/// audit entries (never overwriting an existing non-empty `detail.reason`, e.g. validator codes).
pub(crate) fn enrich_audit_event(
    conn: &Connection,
    evidence_dir: &Path,
    task_id: &str,
    mut ev: Value,
) -> Value {
    let event_name = ev.get("event").and_then(Value::as_str).unwrap_or("");
    if !matches!(event_name, "evidence_blocked" | "rework" | "evidence_rejected") {
        return ev;
    }
    let Some(evidence_id) = ev
        .get("detail")
        .and_then(|d| non_empty_trimmed(d.get("evidence_id")))
    else {
        return ev;
    };
    let payload_path = evidence_payload_path_for_task(conn, task_id, &evidence_id);
    let (reason, findings) = extract_evidence_feedback(
        conn,
        evidence_dir,
        task_id,
        &evidence_id,
        payload_path.as_deref(),
    );
    if let Some(detail) = ev.get_mut("detail").and_then(Value::as_object_mut) {
        if non_empty_trimmed(detail.get("reason")).is_none() {
            if let Some(r) = reason {
                detail.insert("reason".into(), Value::String(r));
            }
        }
        if non_empty_findings(detail.get("findings")).is_empty() && !findings.is_empty() {
            detail.insert("findings".into(), Value::Array(findings));
        }
    }
    ev
}

/// Enrich all `evidence` and verdict-related `audit` entries in a merged timeline slice.
pub(crate) fn enrich_timeline_entries(
    conn: &Connection,
    evidence_dir: &Path,
    task_id: &str,
    entries: &mut [Value],
) {
    for entry in entries.iter_mut() {
        let entry_type = entry
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let owned = std::mem::take(entry);
        *entry = match entry_type.as_str() {
            "evidence" => enrich_evidence_entry(conn, evidence_dir, task_id, owned),
            "audit" => enrich_audit_event(conn, evidence_dir, task_id, owned),
            _ => owned,
        };
    }
}

fn parse_audit_detail(raw: &str) -> Option<Value> {
    serde_json::from_str::<Value>(raw)
        .ok()
        .filter(Value::is_object)
}

fn is_post_unblock_pickup_transition(from: &str, to: &str) -> bool {
    matches!(
        (from, to),
        ("blocked", "requeued")
            | ("requeued", "dispatched" | "accepted" | "running")
            | ("dispatched", "accepted" | "running")
            | ("accepted", "running")
    )
}

/// Return rework feedback if the task's most recent transition into `blocked`
/// came from `decision = "fail"` or `decision = "rework"` reaching the rework cap.
pub(crate) fn find_blocking_rework_evidence(
    conn: &Connection,
    evidence_dir: &Path,
    task_id: &str,
) -> Option<ReworkFeedback> {
    let mut stmt = conn
        .prepare(
            "SELECT event, detail
             FROM task_audit
             WHERE task_id = ?1
             ORDER BY seq DESC
             LIMIT 30",
        )
        .ok()?;
    let rows = stmt
        .query_map([task_id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })
        .ok()?;
    for row in rows.flatten() {
        let (event, detail_raw) = row;
        let Some(detail) = parse_audit_detail(&detail_raw) else {
            continue;
        };
        if detail.get("to").and_then(Value::as_str) != Some("blocked") {
            continue;
        }
        let decision = detail
            .get("decision")
            .and_then(Value::as_str)
            .unwrap_or("");
        let is_fail_block = event == "evidence_blocked" && decision == "fail";
        let is_rework_cap_block = event == "rework";
        if !is_fail_block && !is_rework_cap_block {
            return None;
        }
        let evidence_id = non_empty_trimmed(detail.get("evidence_id"))?;
        let effective_decision = if is_fail_block { "fail" } else { "rework" };
        return Some(load_rework_feedback(
            conn,
            evidence_dir,
            task_id,
            &evidence_id,
            effective_decision,
        ));
    }
    None
}

/// Return active rework feedback for an open task (`requeued` / `running` / `accepted` /
/// `dispatched`) when the latest relevant audit event is a `rework`, `decision=fail`,
/// or `owner_thread_unblocked` following one.
pub(crate) fn find_active_rework_evidence(
    conn: &Connection,
    evidence_dir: &Path,
    task_id: &str,
) -> Option<ReworkFeedback> {
    let mut stmt = conn
        .prepare(
            "SELECT event, detail
             FROM task_audit
             WHERE task_id = ?1
             ORDER BY seq DESC
             LIMIT 20",
        )
        .ok()?;
    let rows = stmt
        .query_map([task_id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })
        .ok()?;
    for row in rows.flatten() {
        let (event, detail_raw) = row;
        let detail = parse_audit_detail(&detail_raw);
        match event.as_str() {
            "evidence_blocked" => {
                let d = detail.as_ref()?;
                if d.get("decision").and_then(Value::as_str) != Some("fail") {
                    return None;
                }
                let evidence_id = non_empty_trimmed(d.get("evidence_id"))?;
                return Some(load_rework_feedback(
                    conn,
                    evidence_dir,
                    task_id,
                    &evidence_id,
                    "fail",
                ));
            }
            "rework" => {
                let d = detail.as_ref()?;
                let evidence_id = non_empty_trimmed(d.get("evidence_id"))?;
                return Some(load_rework_feedback(
                    conn,
                    evidence_dir,
                    task_id,
                    &evidence_id,
                    "rework",
                ));
            }
            "owner_thread_unblocked" => {
                let d = detail.as_ref()?;
                let evidence_id = non_empty_trimmed(d.get("evidence_id"))?;
                let decision = non_empty_trimmed(d.get("decision"))
                    .unwrap_or_else(|| "fail".to_string());
                return Some(load_rework_feedback(
                    conn,
                    evidence_dir,
                    task_id,
                    &evidence_id,
                    &decision,
                ));
            }
            "transition" => {
                let d = detail.as_ref()?;
                let from = d.get("from").and_then(Value::as_str).unwrap_or("");
                let to = d.get("to").and_then(Value::as_str).unwrap_or("");
                if is_post_unblock_pickup_transition(from, to) {
                    continue;
                }
                return None;
            }
            _ => return None,
        }
    }
    None
}

/// Stamp rework action metadata onto a member `next_task` item.
pub(crate) fn annotate_member_rework_task(
    task: &mut Value,
    info: &ReworkFeedback,
    requires_owner_continue: bool,
) {
    let Some(obj) = task.as_object_mut() else {
        return;
    };
    obj.insert("action".into(), Value::String("rework".to_string()));
    obj.insert(
        "action_label".into(),
        Value::String(REWORK_ACTION_LABEL.to_string()),
    );
    obj.insert(
        "rework_evidence_id".into(),
        Value::String(info.evidence_id.clone()),
    );
    obj.insert(
        "rework_decision".into(),
        Value::String(info.decision.clone()),
    );
    if let Some(reason) = &info.reason {
        obj.insert("rework_reason".into(), Value::String(reason.clone()));
    }
    if !info.findings.is_empty() {
        obj.insert(
            "rework_findings".into(),
            Value::Array(info.findings.clone()),
        );
    }
    if requires_owner_continue {
        obj.insert("requires_owner_continue".into(), Value::Bool(true));
    }
}

/// Conservative exact match for owner replies instructing a blocked rework task to continue.
pub(crate) fn is_continue_reply_text(body: &str) -> bool {
    let normalized = body
        .trim()
        .trim_end_matches(['.', '!'])
        .trim()
        .to_ascii_lowercase();
    CONTINUE_REPLY_PHRASES.contains(&normalized.as_str())
}

/// If `reply_body` is an unambiguous continue command posted by the owner on a
/// blocker thread whose linked task is currently `blocked` after `decision=fail`
/// (or rework cap), transition the task to `requeued` (preserving assignee) and
/// record an explicit `owner_thread_unblocked` audit event.
pub(crate) fn maybe_unblock_task_from_owner_reply(
    conn: &Connection,
    evidence_dir: &Path,
    thread_id: &str,
    comment_id: Option<&str>,
    author: &str,
    reply_body: &str,
) -> Option<(String, String)> {
    if !is_continue_reply_text(reply_body) {
        return None;
    }
    let thread_row: Option<(Option<String>, String)> = conn
        .query_row(
            "SELECT task_id, kind FROM threads WHERE thread_id = ?1 LIMIT 1",
            [thread_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .ok()
        .flatten();
    let (Some(task_id), kind) = thread_row? else {
        return None;
    };
    let task_id = task_id.trim().to_string();
    if task_id.is_empty() || kind != "blocker" {
        return None;
    }
    let status: Option<String> = conn
        .query_row(
            "SELECT status FROM tasks WHERE task_id = ?1 LIMIT 1",
            [&task_id],
            |r| r.get(0),
        )
        .optional()
        .ok()
        .flatten();
    if status.as_deref() != Some("blocked") {
        return None;
    }
    let blocking = find_blocking_rework_evidence(conn, evidence_dir, &task_id)?;
    let _ = db::transition_task(conn, &task_id, "requeued", author, None, None, None).ok()?;
    let detail = json!({
        "from": "blocked",
        "to": "requeued",
        "thread_id": thread_id,
        "comment_id": comment_id,
        "reply": reply_body.trim(),
        "evidence_id": blocking.evidence_id,
        "decision": blocking.decision,
    });
    let _ = conn.execute(
        "INSERT INTO task_audit (task_id, at, actor, event, detail)
         VALUES (?1, ?2, ?3, 'owner_thread_unblocked', ?4)",
        params![task_id, db::now_ms(), author, detail.to_string()],
    );
    Some((task_id, "requeued".to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn continue_reply_phrases_are_exact_and_conservative() {
        for ok in [
            "계속",
            "  계속! ",
            "계속 진행.",
            "진행",
            "진행하세요",
            "재개",
            "continue",
            "Continue.",
            "PROCEED!",
            "resume",
        ] {
            assert!(is_continue_reply_text(ok), "expected match for {ok:?}");
        }
        for no in [
            "",
            "계속 실패하면 보류해",
            "계속 진행하지 마세요",
            "진행 중단",
            "do not continue",
            "hold",
            "취소",
        ] {
            assert!(!is_continue_reply_text(no), "expected reject for {no:?}");
        }
    }

    #[test]
    fn thread_comment_feedback_parser_splits_reason_and_findings() {
        assert_eq!(
            parse_thread_comment_feedback("테스트 실패\nFindings: case A; case B"),
            (
                Some("테스트 실패".to_string()),
                vec![json!("case A"), json!("case B")]
            )
        );
        assert_eq!(
            parse_thread_comment_feedback("재작업 2회 도달로 차단됨.\n오류 수정 필요\nFindings: f1"),
            (Some("오류 수정 필요".to_string()), vec![json!("f1")])
        );
        assert_eq!(
            parse_thread_comment_feedback("Automated verification triggered human review."),
            (None, Vec::new())
        );
    }
}
