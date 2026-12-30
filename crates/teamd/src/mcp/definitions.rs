use crate::http_proto::HttpRequest;
use serde_json::{json, Value};
pub(super) fn compact_tools_enabled(req: &HttpRequest) -> bool {
    [
        req.query.get("compact_tools").map(String::as_str),
        req.header("x-mcp-compact-tools"),
    ]
    .into_iter()
    .flatten()
    .any(|v| {
        let trimmed = v.trim();
        trimmed.eq_ignore_ascii_case("1") || trimmed.eq_ignore_ascii_case("true")
    })
}

pub(super) fn search_mcp_tools(query: &str, include_schemas: bool) -> Value {
    search_tools_in(mcp_tool_definitions(), query, include_schemas)
}

pub(super) fn search_tools_in(tools: Value, query: &str, include_schemas: bool) -> Value {
    let tokens: Vec<String> = query
        .split_whitespace()
        .map(|s| s.to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    let tools = tools.as_array().cloned().unwrap_or_default();
    let total = tools.len();
    let matched: Vec<Value> = tools
        .into_iter()
        .filter(|t| {
            if tokens.is_empty() {
                return true;
            }
            let props = t["inputSchema"]["properties"]
                .as_object()
                .map(|p| p.keys().cloned().collect::<Vec<_>>().join(" "))
                .unwrap_or_default();
            let haystack = format!(
                "{} {} {}",
                t["name"].as_str().unwrap_or(""),
                t["description"].as_str().unwrap_or(""),
                props
            )
            .to_ascii_lowercase();
            tokens.iter().all(|tok| haystack.contains(tok))
        })
        .map(|mut t| {
            if !include_schemas {
                if let Some(obj) = t.as_object_mut() {
                    obj.remove("inputSchema");
                }
            }
            t
        })
        .collect();
    let count = matched.len();
    json!({
        "compact_mode": true,
        "total_tools": total,
        "matched_count": count,
        "tools": matched,
    })
}

pub(super) fn meta_tool_definitions() -> Value {
    json!([
        {
            "name": "team_search_tools",
            "description": "Search the teamd MCP tool catalog by keyword to discover tool names and input schemas.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": {
                        "type": "string",
                        "description": "Optional whitespace-separated keywords matching tool name, description, or parameter names. Empty returns all tools."
                    },
                    "include_schemas": {
                        "type": "boolean",
                        "description": "Include full JSON inputSchema for each matched tool (default true)."
                    }
                }
            }
        },
        {
            "name": "team_call_tool",
            "description": "Invoke an underlying peers-team MCP tool by name with a JSON arguments object.",
            "inputSchema": {
                "type": "object",
                "required": ["name"],
                "properties": {
                    "name": {
                        "type": "string",
                        "description": "Exact underlying tool name discovered via team_search_tools."
                    },
                    "arguments": {
                        "type": "object",
                        "description": "JSON arguments object forwarded to the underlying tool."
                    }
                }
            }
        }
    ])
}

/// `ask_user_question` tool definition parsed from a JSON literal (the nested
/// questions/options schema is too deep for the `json!` macro's recursion limit).
const ASK_USER_QUESTION_TOOL_JSON: &str = r#"{
    "name": "ask_user_question",
    "description": "Ask the human operator a structured question card (multiple-choice questions with optional free text) on a decision thread; auto-creates a needs_human thread when thread_id is omitted, pushes a proactive broker notification, and returns the interaction id for later answer pickup via check_decisions.",
    "inputSchema": {
        "type": "object",
        "required": ["questions"],
        "properties": {
            "thread_id": { "type": "string", "description": "Existing thread to attach the question card to." },
            "project_id": { "type": "string", "description": "Target project when auto-creating a thread." },
            "task_id": { "type": "string", "description": "Optional linked task." },
            "title": { "type": "string", "description": "Title for the auto-created thread." },
            "timeout_sec": { "type": "integer", "description": "Answer deadline in seconds (60..=604800, default 1800)." },
            "questions": {
                "type": "array",
                "minItems": 1,
                "maxItems": 10,
                "items": {
                    "type": "object",
                    "required": ["id", "header", "prompt", "options"],
                    "properties": {
                        "id": { "type": "string" },
                        "header": { "type": "string", "description": "Short header (<= 32 chars, recommended <= 12)." },
                        "prompt": { "type": "string", "description": "Question text (<= 2000 chars)." },
                        "multi_select": { "type": "boolean" },
                        "allow_free_text": { "type": "boolean" },
                        "options": {
                            "type": "array",
                            "minItems": 2,
                            "maxItems": 4,
                            "items": {
                                "type": "object",
                                "required": ["value", "label"],
                                "properties": {
                                    "value": { "type": "string" },
                                    "label": { "type": "string" },
                                    "description": { "type": "string" },
                                    "preview": { "type": "string", "description": "Optional preview content (<= 4096 bytes)." }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}"#;

/// UXI task/worklog/branch/roster tool definitions kept as a JSON literal so
/// the embedded MCP catalog does not exceed the `json!` macro recursion limit.
const UXI_TOOL_DEFINITIONS_JSON: &str = r#"[
    {
        "name": "create_task",
        "description": "Create a WBS task with UXI detail fields (description, spec link/path, issue link/number, acceptance criteria, dependencies, schedule) and broadcast a team update.",
        "inputSchema": {
            "type": "object",
            "required": ["title"],
            "properties": {
                "title": { "type": "string" },
                "project_id": { "type": "string", "description": "Optional; inferred from the first active project when omitted." },
                "area_id": { "type": "string", "description": "Optional; inferred as the project's first area when omitted." },
                "milestone_id": { "type": "string" },
                "priority": { "type": "string", "enum": ["P0", "P1", "P2"] },
                "status": { "type": "string", "enum": ["queued", "dispatched", "accepted", "running"], "default": "queued" },
                "assignee_id": { "type": "string" },
                "assignee_kind": { "type": "string", "enum": ["agent", "human"] },
                "assignee_person_id": { "type": "string", "description": "Human assignee ID ('owner' or invited person_id)." },
                "verifier_id": { "type": "string" },
                "description": { "type": "string" },
                "spec_url": { "type": "string", "description": "http:// or https:// URL only." },
                "spec_path": { "type": "string" },
                "issue_url": { "type": "string", "description": "http:// or https:// URL only." },
                "issue_number": { "type": "integer" },
                "acceptance_criteria": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "required": ["text"],
                        "properties": {
                            "text": { "type": "string" },
                            "done": { "type": "boolean" }
                        }
                    }
                },
                "depends_on": { "type": "array", "items": { "type": "string" } },
                "start_at": { "type": "integer", "description": "Epoch milliseconds." },
                "due_at": { "type": "integer", "description": "Epoch milliseconds." },
                "actor": { "type": "string" }
            }
        }
    },
    {
        "name": "update_task",
        "description": "Update only supplied WBS task detail fields (description, spec/issue links, acceptance criteria, priority, area, milestone, schedule) with optional optimistic locking via expected_version, and broadcast a team update.",
        "inputSchema": {
            "type": "object",
            "required": ["task_id"],
            "properties": {
                "task_id": { "type": "string" },
                "expected_version": { "type": "integer", "minimum": 1, "description": "Optional optimistic lock version from the last task read; fails with a conflict error when the task was updated concurrently." },
                "title": { "type": "string" },
                "description": { "type": "string" },
                "spec_url": { "type": "string", "description": "http:// or https:// URL only." },
                "spec_path": { "type": "string" },
                "issue_url": { "type": "string", "description": "http:// or https:// URL only." },
                "issue_number": { "type": "integer" },
                "acceptance_criteria": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "required": ["text"],
                        "properties": {
                            "text": { "type": "string" },
                            "done": { "type": "boolean" }
                        }
                    }
                },
                "priority": { "type": "string", "enum": ["P0", "P1", "P2"] },
                "assignee_id": { "type": ["string", "null"] },
                "assignee_kind": { "type": ["string", "null"], "enum": ["agent", "human", null] },
                "assignee_person_id": { "type": ["string", "null"], "description": "Human assignee ID ('owner' or invited person_id)." },
                "area_id": { "type": "string" },
                "milestone_id": { "type": "string" },
                "start_at": { "type": "integer", "description": "Epoch milliseconds." },
                "due_at": { "type": "integer", "description": "Epoch milliseconds." },
                "actor": { "type": "string" }
            }
        }
    },
    {
        "name": "log_task_entry",
        "description": "Append a typed worklog/comment/blocker/decision entry to a task timeline, optionally with mentions and evidence reference.",
        "inputSchema": {
            "type": "object",
            "required": ["task_id", "body"],
            "properties": {
                "task_id": { "type": "string" },
                "body": { "type": "string" },
                "entry_kind": { "type": "string", "enum": ["worklog", "comment", "blocker", "decision"], "default": "worklog" },
                "mentions": { "type": "array", "items": { "type": "string" } },
                "evidence_ref": { "type": "string" },
                "author": { "type": "string" }
            }
        }
    },
    {
        "name": "get_task_timeline",
        "description": "Read a task's merged worklog/comment/blocker/decision/audit/evidence timeline with optional type filtering and pagination (limit default 50, max 200; optional offset).",
        "inputSchema": {
            "type": "object",
            "required": ["task_id"],
            "properties": {
                "task_id": { "type": "string" },
                "entry_kind": { "type": "string", "enum": ["all", "worklog", "comment", "blocker", "decision", "audit", "evidence"], "default": "all" },
                "limit": { "type": "integer", "minimum": 1, "maximum": 200, "description": "Page size (default 50, clamped to 1..=200). Takes the last N entries when offset is omitted." },
                "offset": { "type": "integer", "minimum": 0, "description": "Zero-based start offset for forward pagination." }
            }
        }
    },
    {
        "name": "list_area_commits",
        "description": "List area branch context for the UXI dashboard: recent commits (with safe local-git fallback), PR metadata, changed files, and CI checks.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "area_id": { "type": "string" },
                "project_id": { "type": "string" },
                "limit": { "type": "integer", "minimum": 1, "maximum": 30, "default": 10 }
            }
        }
    },
    {
        "name": "update_area",
        "description": "Update an area's human-readable description, scope globs, or owner host, then broadcast area_updated. Accepts area_id, or area_name with optional project_id. Machine device tokens can update description only; changing scope_globs or owner_host_id requires a human owner.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "area_id": { "type": "string" },
                "area_name": { "type": "string" },
                "project_id": { "type": "string", "description": "Optional project filter when resolving area_name." },
                "description": { "type": "string" },
                "scope_globs": { "type": "array", "items": { "type": "string" } },
                "owner_host_id": { "type": "string" }
            }
        }
    },
    {
        "name": "update_project",
        "description": "Update a project's deploy_url, human-readable description, or canonical structured portfolio summary. Structured overview/work/submission_id/deploy_note/team fields are merged into [개요]/[작품]/[신청 ID]/[배포]/[팀원] lines while preserving known extra tags. Machine device tokens cannot change administrative project settings.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "project_id": { "type": "string", "description": "Optional; inferred from the first active project when omitted." },
                "description": { "type": "string", "description": "Full replacement description when no structured fields are supplied; otherwise used as the merge base." },
                "overview": { "type": "string", "description": "Canonical [개요] summary line; empty string removes the tag." },
                "work": { "type": "string", "description": "Canonical [작품] summary line; empty string removes the tag." },
                "submission_id": { "type": "string", "description": "Canonical [신청 ID] summary line; empty string removes the tag." },
                "deploy_note": { "type": "string", "description": "Optional canonical [배포] note; empty string removes the tag." },
                "team": { "type": "string", "description": "Optional canonical [팀원] note; empty string removes the tag." },
                "deploy_url": { "type": "string", "description": "http:// or https:// URL only; empty string clears it." },
                "name": { "type": "string", "description": "Human owner only." },
                "status": { "type": "string", "enum": ["active", "paused", "archived"], "description": "Human owner only." },
                "deploy_env": { "type": "string", "description": "Human owner only." }
            }
        }
    },
    {
        "name": "list_project_members",
        "description": "List a project's explicit member roster plus inferred participants from area ownership, task assignment, verification, and thread authorship.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "project_id": { "type": "string", "description": "Optional; inferred from the first active project when omitted." }
            }
        }
    },
    {
        "name": "assign_project_member",
        "description": "Assign or update an agent's project role and owned areas in the project roster, or remove the explicit assignment with remove=true.",
        "inputSchema": {
            "type": "object",
            "required": ["peer_id"],
            "properties": {
                "peer_id": { "type": "string" },
                "project_id": { "type": "string", "description": "Optional; inferred from the first active project when omitted." },
                "project_role": { "type": "string", "default": "contributor" },
                "owned_area_ids": { "type": "array", "items": { "type": "string" }, "default": [] },
                "notes": { "type": "string", "default": "" },
                "remove": { "type": "boolean", "default": false }
            }
        }
    }
]"#;

pub(super) fn mcp_tool_definitions() -> Value {
    let mut defs = json!([
        {
            "name": "team_overview",
            "description": "Fetch project/milestone KPI summary, repo TODO progress, and pending decision counts.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "project_id": { "type": "string" },
                    "milestone_id": { "type": "string" }
                }
            }
        },
        {
            "name": "list_tasks",
            "description": "List tasks filtered by project, milestone, status, or area.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "project_id": { "type": "string" },
                    "milestone_id": { "type": "string" },
                    "status": { "type": "string" },
                    "area_id": { "type": "string" },
                    "assignee_kind": { "type": "string", "enum": ["human", "agent", "none", "unassigned"] },
                    "assignee_person_id": { "type": "string" },
                    "mine": { "type": "boolean" }
                }
            }
        },
        {
            "name": "next_task",
            "description": "Return what you can work on now (your own open tasks first, then free tasks by priority), other agents' finished work that you can check with submit_evidence (tasks_to_check), tasks that still wait for others, open human inbox items, and recent resolved ADR decisions.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "project_id": { "type": "string" },
                    "area_id": { "type": "string" },
                    "host_id": { "type": "string" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 50, "description": "Most tasks to return (default 10)." }
                }
            }
        },
        {
            "name": "claim_task",
            "description": "Take a task: you become its owner and hold it for 60 minutes; heartbeat with the task_id renews that. Fails when another agent holds the task or it waits for other tasks. Also reports a status change: `verifying` when your work is ready for another agent's check, `blocked` with a reason. You cannot set verified or done: a passing submit_evidence and the merge do that, or a person. Pass target_head from `git rev-parse HEAD` when known to link verification evidence.",
            "inputSchema": {
                "type": "object",
                "required": ["task_id"],
                "properties": {
                    "task_id": { "type": "string" },
                    "status": { "type": "string", "enum": ["queued", "dispatched", "accepted", "running", "verifying", "blocked", "cancelled"] },
                    "actor": { "type": "string" },
                    "close_reason": { "type": "string" },
                    "target_head": { "type": "string", "description": "Optional commit hash from `git rev-parse HEAD` used to link verification evidence to this task." }
                }
            }
        },
        {
            "name": "heartbeat",
            "description": "Refresh agent/device online status and optional active task lease. Include target_head from `git rev-parse HEAD` when reporting a fork_id so evidence links directly to this task.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "host_id": { "type": "string" },
                    "display_name": { "type": "string" },
                    "task_id": { "type": "string" },
                    "fork_id": { "type": "string" },
                    "target_head": { "type": "string", "description": "Optional commit hash from `git rev-parse HEAD` used to link verification evidence to this task." },
                    "phase": { "type": "string" },
                    "task_kind": { "type": "string" },
                    "ack_comment_ids": { "type": "array", "items": { "type": "string" }, "description": "Optional task comment IDs received in a previous heartbeat's pending_notes to acknowledge as read." }
                }
            }
        },
        {
            "name": "submit_evidence",
            "description": "Submit the result of checking another agent's work, without claiming the task; you cannot pass your own. Goes through peers-team's 6-stage validator (commit binding, cross-model family, merge_danger one-way risk auto-thread, telemetry).",
            "inputSchema": {
                "type": "object",
                "required": ["task_id", "fork_id", "target_head", "decision", "producer_model", "merge_danger"],
                "properties": {
                    "task_id": { "type": "string" },
                    "fork_id": { "type": "string", "description": "Fork or work-item identifier. For work without code, reuse the task's fork_id or task_id." },
                    "target_head": { "type": "string", "description": "Commit SHA being checked. For work without code or git commits, use \"no-code\"." },
                    "decision": { "type": "string", "enum": ["pass", "rework", "fail", "human"] },
                    "producer_model": { "type": "string" },
                    "coder_model": { "type": "string", "description": "Model that wrote the change. Its family must differ from producer_model." },
                    "assignee_model": { "type": "string", "description": "Same as coder_model." },
                    "reason": { "type": "string" },
                    "findings": { "type": "array" },
                    "checked_commands": { "type": "array" },
                    "artifacts": { "type": "array" },
                    "merge_danger": {
                        "type": "object",
                        "required": ["door", "blast_radius"],
                        "properties": {
                            "door": { "type": "string", "enum": ["two-way", "one-way"] },
                            "blast_radius": { "type": "string" }
                        }
                    },
                    "input_tokens": { "type": "integer" },
                    "output_tokens": { "type": "integer" },
                    "cost_usd": { "type": "number" },
                    "duration_ms": { "type": "integer" },
                    "idempotency_key": { "type": "string" }
                }
            }
        },
        {
            "name": "open_decision",
            "description": "Open a decision, risk, or blocker thread for the human operator (triggers proactive push if broker is configured).",
            "inputSchema": {
                "type": "object",
                "required": ["title", "body"],
                "properties": {
                    "project_id": { "type": "string" },
                    "title": { "type": "string" },
                    "body": { "type": "string" },
                    "kind": { "type": "string", "enum": ["decision", "risk", "blocker", "agreement", "note"] },
                    "severity": { "type": "string", "enum": ["info", "warn", "critical"] },
                    "area_id": { "type": "string" },
                    "task_id": { "type": "string" },
                    "needs_human": { "type": "boolean" },
                    "decision_question": { "type": "string" },
                    "context_summary": { "type": "string" },
                    "options": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "required": ["id", "label"],
                            "properties": {
                                "id": { "type": "string" },
                                "label": { "type": "string" },
                                "detail": { "type": "string" },
                                "recommended": { "type": "boolean" }
                            }
                        }
                    },
                    "recommendation": { "type": "string" },
                    "approve_effect": { "type": "string" },
                    "reject_effect": { "type": "string" },
                    "waiting_on": { "type": "string", "enum": ["human", "external", "agent", "none"] },
                    "waiting_reason": { "type": "string" },
                    "author": { "type": "string" }
                }
            }
        },
        {
            "name": "update_decision",
            "description": "Update a decision thread's concise title or structured decision brief fields, including decision_question, context_summary, options, recommendation, effects, and waiting_on/waiting_reason, then broadcast thread_updated.",
            "inputSchema": {
                "type": "object",
                "required": ["thread_id"],
                "properties": {
                    "thread_id": { "type": "string" },
                    "title": { "type": "string" },
                    "kind": { "type": "string", "enum": ["decision", "risk", "blocker", "agreement"] },
                    "severity": { "type": "string", "enum": ["info", "warn", "critical"] },
                    "status": {
                        "type": "string",
                        "enum": ["open", "needs_human", "resolved", "deferred"],
                        "description": "open|needs_human (resolved/deferred requires human owner)"
                    },
                    "decision_question": { "type": "string" },
                    "context_summary": { "type": "string" },
                    "options": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "required": ["id", "label"],
                            "properties": {
                                "id": { "type": "string" },
                                "label": { "type": "string" },
                                "detail": { "type": "string" },
                                "recommended": { "type": "boolean" }
                            }
                        }
                    },
                    "recommendation": { "type": "string" },
                    "approve_effect": { "type": "string" },
                    "reject_effect": { "type": "string" },
                    "waiting_on": { "type": "string", "enum": ["human", "external", "agent", "none"] },
                    "waiting_reason": { "type": "string" }
                }
            }
        },
        {
            "name": "check_decisions",
            "description": "Inspect open inbox items, threads/ADR resolutions, and structured thread interactions (open + answered question cards) so agents stay aligned with human rulings.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "project_id": { "type": "string" },
                    "thread_id": { "type": "string", "description": "Scope interactions to a single thread." },
                    "task_id": { "type": "string", "description": "Scope interactions to a task." },
                    "status": { "type": "string", "enum": ["open", "needs_human", "resolved", "all"] }
                }
            }
        },
        {
            "name": "gateway_list_connections",
            "description": "List enabled central MCP gateway upstream connections and the effective 3-tier ACL rule summary (default-deny, deny-wins). Secrets are encrypted at rest and never exposed.",
            "inputSchema": {
                "type": "object",
                "properties": {}
            }
        },
        {
            "name": "gateway_call_tool",
            "description": "Invoke a tool on a registered upstream MCP connection through the central gateway: the 3-tier ACL (project -> thread/area -> tool) is evaluated first; denied tools fail, one-way/destructive tools are demoted to a human approval_gate proposal card, and only pre-approved tools are forwarded upstream with the decrypted bearer secret.",
            "inputSchema": {
                "type": "object",
                "required": ["connection", "tool_name"],
                "properties": {
                    "connection": { "type": "string", "description": "Registered connection conn_id or name." },
                    "tool_name": { "type": "string", "description": "Upstream tool to call." },
                    "arguments": { "type": "object", "description": "JSON arguments forwarded to the upstream tool." },
                    "project_id": { "type": "string", "description": "Project scope for the ACL tier match." },
                    "thread_id": { "type": "string", "description": "Thread scope for the ACL tier match and the approval proposal target." },
                    "area_id": { "type": "string", "description": "Area scope used when thread_id is absent." }
                }
            }
        }
    ]);
    // `ask_user_question`'s nested questions/options schema is too deep for the
    // `json!` macro's recursion limit, so append it from a parsed JSON literal.
    if let Some(defs) = defs.as_array_mut() {
        defs.push(
            serde_json::from_str(ASK_USER_QUESTION_TOOL_JSON)
                .expect("ASK_USER_QUESTION_TOOL_JSON is valid JSON"),
        );
        let mut uxi_defs: Vec<Value> = serde_json::from_str(UXI_TOOL_DEFINITIONS_JSON)
            .expect("UXI_TOOL_DEFINITIONS_JSON is valid JSON");
        defs.append(&mut uxi_defs);
    }
    defs
}
