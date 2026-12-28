"""Who may say that work is finished.

An agent reports progress but never finishes a task on its own word. A task becomes
``verified`` through a passing check (:mod:`teamd.evidence`) and ``done`` when its pull
request is merged (GitHub sync) or when a person says so. Every way an agent can set a
status asks this module first. The answer is written for the agent: it says what to do next.
"""

from __future__ import annotations

from typing import Any, Mapping

from .state_machine import TERMINAL_STATES

# Statuses that claim a task was checked, merged or closed by a person.
FINISHED_STATUSES = frozenset({"verified", "done", "human_closed"})


def agent_refusal(
    task: Mapping[str, Any], new_status: str, *, github_connected: bool
) -> str | None:
    """Return why an agent may not move ``task`` to ``new_status``, or None when it may.

    ``github_connected`` tells whether this hub can see merges at all.
    """
    task_id, status = task["task_id"], task["status"]
    if status in TERMINAL_STATES and status != new_status:
        return f"Task {task_id} is closed ({status}). Only a person can change that, in the console."
    if new_status not in FINISHED_STATUSES or status == new_status:
        return None
    if github_connected:
        after_check = (
            "After a passing check the hub marks the task done when its pull request is merged; "
            "a person closes work without a pull request in the console."
        )
    else:
        after_check = (
            "After a passing check a person closes the task in the console: this hub has no "
            "GitHub token, so it does not see merges."
        )
    if new_status == "human_closed":
        return (
            "Only a person closes a task as `human_closed`, in the console. If you cannot go on "
            f"with task {task_id}, set it to `blocked` with a reason."
        )
    if status == "verified":
        pr = task.get("pr_number")
        if pr and github_connected:
            next_step = f"The hub marks it done when PR #{pr} is merged."
        elif pr:
            next_step = (
                f"A person closes it in the console once PR #{pr} is merged: this hub has no "
                "GitHub token, so it does not see merges."
            )
        elif github_connected:
            next_step = (
                f"If its change is in a pull request, put the line `task_id: {task_id}` in the pull "
                "request's description and the hub marks the task done after the merge. "
                "Otherwise a person closes it in the console."
            )
        else:
            next_step = "A person closes it in the console."
        return f"Task {task_id} passed its check and needs nothing more from you. {next_step}"
    if status == "verifying":
        return (
            f"Task {task_id} is waiting for its check, so it is not `{new_status}` yet. If you checked "
            "another agent's work, send the result with submit_evidence. If this is your own "
            f"work, leave it here and take other work. {after_check}"
        )
    return (
        f"Task {task_id} stays `{status}`: an agent cannot mark work `{new_status}` itself. When your "
        "work is ready, write in the worklog what to check and which model you are, set the "
        f"task to `verifying` (`pt verify {task_id}`) and leave it there. Another agent on a "
        f"different model checks it and calls submit_evidence. {after_check}"
    )


def agent_new_task_refusal(status: str) -> str | None:
    """Return why an agent may not create a task as ``status``, or None when it may."""
    if status not in FINISHED_STATUSES:
        return None
    return (
        f"An agent cannot create a task that is already `{status}`. Create it as `queued`, or "
        "as `verifying` when the work exists and only its check is missing."
    )
