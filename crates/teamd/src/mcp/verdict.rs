//! Turns the flat `submit_evidence` arguments into the bundle the evidence validator reads.

use serde_json::{json, Map, Value};

/// Fields the validator looks for inside `verdict`, but that `submit_evidence` publishes flat.
const VERDICT_FIELDS: &[&str] = &[
    "fork_id",
    "target_head",
    "decision",
    "reason",
    "findings",
    "checked_commands",
    "artifacts",
    "merge_danger",
    "producer_model",
];

/// Build the payload for `evidence::ingest_evidence`. Arguments that already carry a
/// `verdict` object, as a reporter sends it, are kept as they are.
pub(super) fn evidence_payload(args: &Value) -> Value {
    let mut payload = args.as_object().cloned().unwrap_or_default();
    payload.entry("schema_version").or_insert(json!(2));

    if !payload.get("verdict").is_some_and(Value::is_object) {
        let verdict: Map<String, Value> = VERDICT_FIELDS
            .iter()
            .filter_map(|&field| Some((field.to_string(), payload.remove(field)?)))
            .collect();
        payload.insert("verdict".into(), Value::Object(verdict));
    }
    if !payload.contains_key("assignee_model") {
        if let Some(coder) = payload.get("coder_model").cloned() {
            payload.insert("assignee_model".into(), coder);
        }
    }
    if !payload.contains_key("telemetry") {
        let mut telemetry: Map<String, Value> = ["input_tokens", "output_tokens", "cost_usd"]
            .iter()
            .filter_map(|&field| Some((field.to_string(), payload.remove(field)?)))
            .collect();
        if telemetry.contains_key("cost_usd") {
            telemetry.insert("cost_status".into(), json!("reported"));
        }
        payload.insert("telemetry".into(), Value::Object(telemetry));
    }
    Value::Object(payload)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flat_arguments_become_a_verdict() {
        let payload = evidence_payload(&json!({
            "task_id": "T-1",
            "decision": "pass",
            "producer_model": "google/gemini",
            "coder_model": "anthropic/claude",
            "input_tokens": 5,
        }));
        assert_eq!(payload["verdict"], json!({"decision": "pass", "producer_model": "google/gemini"}));
        assert_eq!(payload["assignee_model"], "anthropic/claude");
        assert_eq!(payload["telemetry"], json!({"input_tokens": 5}));
        assert_eq!(payload["task_id"], "T-1");
    }

    #[test]
    fn a_complete_bundle_is_left_alone() {
        let bundle = json!({
            "schema_version": 2,
            "fork_id": "F-1",
            "verdict": {"decision": "pass"},
            "assignee_model": "openai/gpt",
            "coder_model": "ignored",
            "telemetry": {"input_tokens": 7},
        });
        assert_eq!(evidence_payload(&bundle), bundle);
    }
}
