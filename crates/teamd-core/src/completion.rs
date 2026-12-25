//! Who may say that work is finished.
//!
//! An agent reports progress but never finishes a task on its own word. A task becomes
//! `verified` through a passing check (`evidence`) and `done` when its pull request is
//! merged (GitHub sync) or when a person says so. Every way an agent can set a status
//! asks this module first. The answer is written for the agent: it says what to do next.

use serde_json::Value;

use crate::state_machine::TERMINAL_STATES;

/// Statuses that claim a task was checked, merged or closed by a person.
pub const FINISHED_STATUSES: &[&str] = &["verified", "done", "human_closed"];

/// Why an agent may not move `task` to `new_status`, or `None` when it may.
///
/// `github_connected` tells whether this hub can see merges at all.
pub fn agent_refusal(task: &Value, new_status: &str, github_connected: bool) -> Option<String> {
    let text = |key: &str| task.get(key).and_then(Value::as_str).unwrap_or("");
    let (id, status) = (text("task_id"), text("status"));
    if TERMINAL_STATES.contains(&status) && status != new_status {
        return Some(format!(
            "Task {id} is closed ({status}). Only a person can change that, in the console."
        ));
    }
    if !FINISHED_STATUSES.contains(&new_status) || status == new_status {
        return None;
    }
    let after_check = if github_connected {
        "After a passing check the hub marks the task done when its pull request is merged; \
         a person closes work without a pull request in the console."
    } else {
        "After a passing check a person closes the task in the console: this hub has no \
         GitHub token, so it does not see merges."
    };
    Some(if new_status == "human_closed" {
        format!(
            "Only a person closes a task as `human_closed`, in the console. If you cannot go on \
             with task {id}, set it to `blocked` with a reason."
        )
    } else if status == "verified" {
        let pr = task.get("pr_number").and_then(Value::as_i64).filter(|&n| n > 0);
        let next = match (pr, github_connected) {
            (Some(n), true) => format!("The hub marks it done when PR #{n} is merged."),
            (Some(n), false) => format!(
                "A person closes it in the console once PR #{n} is merged: this hub has no \
                 GitHub token, so it does not see merges."
            ),
            (None, true) => format!(
                "If its change is in a pull request, put the line `task_id: {id}` in the pull \
                 request's description and the hub marks the task done after the merge. \
                 Otherwise a person closes it in the console."
            ),
            (None, false) => "A person closes it in the console.".to_string(),
        };
        format!("Task {id} passed its check and needs nothing more from you. {next}")
    } else if status == "verifying" {
        format!(
            "Task {id} is waiting for its check, so it is not `{new_status}` yet. If you checked \
             another agent's work, send the result with submit_evidence. If this is your own \
             work, leave it here and take other work. {after_check}"
        )
    } else {
        format!(
            "Task {id} stays `{status}`: an agent cannot mark work `{new_status}` itself. When your \
             work is ready, write in the worklog what to check and which model you are, set the \
             task to `verifying` (`pt verify {id}`) and leave it there. Another agent on a \
             different model checks it and calls submit_evidence. {after_check}"
        )
    })
}

/// Why an agent may not create a task that starts as `status`, or `None` when it may.
pub fn agent_new_task_refusal(status: &str) -> Option<String> {
    FINISHED_STATUSES.contains(&status).then(|| {
        format!(
            "An agent cannot create a task that is already `{status}`. Create it as `queued`, or \
             as `verifying` when the work exists and only its check is missing."
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn refusal(status: &str, new_status: &str, pr: Option<i64>, github: bool) -> Option<String> {
        agent_refusal(
            &json!({"task_id": "T-1", "status": status, "pr_number": pr}),
            new_status,
            github,
        )
    }

    #[test]
    fn agents_report_progress_but_never_finish_a_task() {
        for from in crate::db::VALID_TASK_STATUSES {
            for to in crate::db::VALID_TASK_STATUSES {
                let refused = refusal(from, to, None, true).is_some();
                let claims_finished = matches!(*to, "verified" | "done" | "human_closed");
                let changes_closed = TERMINAL_STATES.contains(from) && from != to;
                assert_eq!(refused, (claims_finished && from != to) || changes_closed, "{from} -> {to}");
            }
        }
        for status in crate::db::VALID_TASK_STATUSES {
            let refused = agent_new_task_refusal(status).is_some();
            assert_eq!(refused, FINISHED_STATUSES.contains(status), "new task as {status}");
        }
    }

    #[test]
    fn a_refusal_says_what_to_do_next() {
        let working = refusal("running", "done", None, true).unwrap();
        assert!(working.contains("`verifying`") && working.contains("submit_evidence"), "{working}");
        assert!(working.contains("when its pull request is merged"), "{working}");

        let checked = refusal("verified", "done", Some(12), true).unwrap();
        assert!(checked.contains("done when PR #12 is merged"), "{checked}");
        let no_github = refusal("verified", "done", Some(12), false).unwrap();
        assert!(no_github.contains("A person closes it"), "{no_github}");
        let no_pr = refusal("verified", "done", None, true).unwrap();
        assert!(no_pr.contains("`task_id: T-1`") && no_pr.contains("a person closes it"), "{no_pr}");

        let closed = refusal("cancelled", "done", None, true).unwrap();
        assert!(closed.contains("Only a person can change that"), "{closed}");
        for from in crate::state_machine::TERMINAL_STATES {
            for to in ["queued", "verifying", "blocked"] {
                let r = refusal(from, to, None, true).unwrap();
                assert!(r.contains("Only a person can change that"), "{from} -> {to}: {r}");
            }
        }
    }
}
