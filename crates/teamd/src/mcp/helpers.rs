use serde_json::{json, Value};
pub(super) fn opt_nonempty<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn validate_optional_http_url(raw: Option<&str>, field: &str) -> Result<Option<String>, String> {
    let Some(raw) = raw else {
        return Ok(None);
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if !(trimmed.starts_with("http://") || trimmed.starts_with("https://")) {
        return Err(format!("{field} must start with http:// or https://."));
    }
    if trimmed
        .chars()
        .any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(format!(
            "{field} must not contain whitespace or control characters."
        ));
    }
    Ok(Some(trimmed.to_string()))
}

pub(super) fn optional_string_arg<'a>(args: &'a Value, key: &str) -> Result<Option<&'a str>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s)),
        Some(_) => Err(format!("{key} must be a string.")),
    }
}

pub(super) fn optional_string_array_arg(args: &Value, key: &str) -> Result<Option<Vec<String>>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(items)) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                let Some(s) = item.as_str() else {
                    return Err(format!("{key} must be an array of strings."));
                };
                let trimmed = s.trim();
                if !trimmed.is_empty() {
                    out.push(trimmed.to_string());
                }
            }
            Ok(Some(out))
        }
        Some(_) => Err(format!("{key} must be an array of strings.")),
    }
}

pub(super) fn optional_integer_arg(args: &Value, key: &str) -> Result<Option<i64>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v
            .as_i64()
            .map(Some)
            .ok_or_else(|| format!("{key} must be an integer.")),
    }
}

pub(super) fn copy_present_fields(args: &Value, payload: &mut Value, fields: &[&str]) {
    let Some(obj) = payload.as_object_mut() else {
        return;
    };
    for field in fields {
        if let Some(value) = args.get(field) {
            obj.insert((*field).to_string(), value.clone());
        }
    }
}

pub(super) fn attach_data_quality_warnings(target: &mut Value, warnings: Vec<&str>) {
    if warnings.is_empty() {
        return;
    }
    if let Some(obj) = target.as_object_mut() {
        obj.insert("data_quality_warnings".to_string(), json!(warnings));
    }
}

pub(super) fn decision_options_empty(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => true,
        Some(Value::Array(items)) => items.is_empty(),
        Some(Value::String(raw)) => {
            let trimmed = raw.trim();
            trimmed.is_empty() || trimmed == "[]"
        }
        Some(_) => false,
    }
}

pub(super) fn set_validated_url(args: &Value, payload: &mut Value, field: &str) -> Result<(), String> {
    if args.get(field).is_none() {
        return Ok(());
    }
    let raw = optional_string_arg(args, field)?;
    let validated = validate_optional_http_url(raw, field)?;
    if let Some(obj) = payload.as_object_mut() {
        obj.insert(
            field.to_string(),
            validated.map(Value::String).unwrap_or(Value::Null),
        );
    }
    Ok(())
}


pub(super) const PROJECT_ADMIN_FIELDS: &[&str] = &[
    "name",
    "status",
    "repo",
    "default_branch",
    "local_path",
    "deploy_env",
    "merge_strategy",
    "ci_ready",
    "ruleset_ready",
    "drift_warn_n",
];

pub(super) const PROJECT_STRUCTURED_FIELDS: &[(&str, &str)] = &[
    ("overview", "개요"),
    ("work", "작품"),
    ("submission_id", "신청 ID"),
    ("deploy_note", "배포"),
    ("team", "팀원"),
];

const PROJECT_DESCRIPTION_TAG_ORDER: &[&str] = &[
    "개요",
    "작품",
    "신청 ID",
    "배포",
    "팀원",
    "상태",
    "계정",
    "아이디어",
];

fn parse_project_description(raw: &str) -> (String, Vec<(String, String)>) {
    let normalized = raw.replace('\r', "");
    let mut occurrences: Vec<(usize, usize, &str)> = Vec::new();
    for tag in PROJECT_DESCRIPTION_TAG_ORDER {
        let needle = format!("[{tag}]");
        for (byte_start, _) in normalized.match_indices(&needle) {
            occurrences.push((byte_start, byte_start + needle.len(), tag));
        }
    }
    occurrences.sort_by_key(|(byte_start, _, _)| *byte_start);

    let Some((first_start, _, _)) = occurrences.first().copied() else {
        return (
            normalized.split_whitespace().collect::<Vec<_>>().join(" "),
            Vec::new(),
        );
    };

    let plain = normalized[..first_start]
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let mut entries: Vec<(String, String)> = Vec::new();
    for (index, (_, byte_end, tag)) in occurrences.iter().enumerate() {
        let next_start = occurrences
            .get(index + 1)
            .map(|(start, _, _)| *start)
            .unwrap_or(normalized.len());
        let value = normalized[*byte_end..next_start]
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        if let Some(pos) = entries.iter().position(|(existing, _)| existing == tag) {
            if !value.is_empty() || entries[pos].1.is_empty() {
                entries[pos].1 = value;
            }
        } else {
            entries.push((tag.to_string(), value));
        }
    }
    (plain, entries)
}

pub(super) fn extract_project_status_tags(raw: &str) -> Vec<String> {
    let normalized = raw.replace('\r', "");
    let mut occurrences: Vec<(usize, usize, &str)> = Vec::new();
    for tag in PROJECT_DESCRIPTION_TAG_ORDER {
        let needle = format!("[{tag}]");
        for (byte_start, _) in normalized.match_indices(&needle) {
            occurrences.push((byte_start, byte_start + needle.len(), tag));
        }
    }
    occurrences.sort_by_key(|(byte_start, _, _)| *byte_start);

    occurrences
        .iter()
        .enumerate()
        .filter_map(|(index, (_, byte_end, tag))| {
            if *tag != "상태" {
                return None;
            }
            let next_start = occurrences
                .get(index + 1)
                .map(|(start, _, _)| *start)
                .unwrap_or(normalized.len());
            Some(
                normalized[*byte_end..next_start]
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" "),
            )
        })
        .collect()
}
fn set_project_description_tag(
    entries: &mut Vec<(String, String)>,
    tag: &str,
    value: &str,
) {
    let trimmed = value.trim();
    if let Some(pos) = entries.iter().position(|(existing, _)| existing == tag) {
        if trimmed.is_empty() {
            entries.remove(pos);
        } else {
            entries[pos].1 = trimmed.to_string();
        }
    } else if !trimmed.is_empty() {
        entries.push((tag.to_string(), trimmed.to_string()));
    }
}

fn validate_structured_summary_value(field: &str, value: &str) -> Result<(), String> {
    if value.chars().any(|c| c.is_control()) {
        return Err(format!(
            "{field} must be a single line without newlines or control characters."
        ));
    }
    for tag in PROJECT_DESCRIPTION_TAG_ORDER {
        if value.contains(&format!("[{tag}]")) {
            return Err(format!(
                "{field} must not contain embedded [{tag}] tag markers."
            ));
        }
    }
    Ok(())
}

pub(super) fn merge_project_description(existing: &str, args: &Value) -> Result<Option<String>, String> {
    let explicit_description = optional_string_arg(args, "description")?;
    let structured_present = PROJECT_STRUCTURED_FIELDS
        .iter()
        .any(|(key, _)| args.get(key).is_some());
    if !structured_present {
        return Ok(explicit_description.map(|s| s.replace('\r', "")));
    }

    let base = explicit_description.unwrap_or(existing);
    let (plain, mut entries) = parse_project_description(base);
    for (key, tag) in PROJECT_STRUCTURED_FIELDS {
        if args.get(key).is_some() {
            let value = optional_string_arg(args, key)?.unwrap_or("");
            validate_structured_summary_value(key, value)?;
            set_project_description_tag(&mut entries, tag, value);
        }
    }

    if !plain.is_empty()
        && args.get("overview").is_none()
        && !entries.iter().any(|(tag, _)| tag == "개요")
    {
        entries.push(("개요".to_string(), plain));
    }

    let mut lines = Vec::new();
    for wanted in PROJECT_DESCRIPTION_TAG_ORDER {
        if let Some((_, value)) = entries.iter().find(|(tag, _)| tag == wanted) {
            let trimmed = value.trim();
            if !trimmed.is_empty() {
                lines.push(format!("[{wanted}] {trimmed}"));
            }
        }
    }
    Ok(Some(lines.join("\n")))
}

pub(super) fn project_description_data_quality_warnings(description: &str) -> Vec<String> {
    let (_, entries) = parse_project_description(description);
    let mut warnings = Vec::new();
    for required in ["개요", "작품", "신청 ID"] {
        let present = entries
            .iter()
            .any(|(tag, value)| tag == required && !value.trim().is_empty());
        if !present {
            warnings.push(format!(
                "Project description is missing required [{required}] summary line; fill it via update_project structured fields."
            ));
        }
    }
    warnings
}

pub(super) fn validated_project_deploy_url(args: &Value) -> Result<Option<String>, String> {
    if args.get("deploy_url").is_none() {
        return Ok(None);
    }
    let raw = optional_string_arg(args, "deploy_url")?.unwrap_or("");
    if raw.is_empty() {
        return Ok(Some(String::new()));
    }
    if raw.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("deploy_url must not contain whitespace or control characters.".to_string());
    }
    if !(raw.starts_with("http://") || raw.starts_with("https://")) {
        return Err("deploy_url must start with http:// or https://.".to_string());
    }
    Ok(Some(raw.to_string()))
}
