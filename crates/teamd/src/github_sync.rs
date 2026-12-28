//! GitHub REST API branch synchronization, drift detection, and area violation checks.

use rand::Rng;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::time::Duration;

pub const AREA_VIOLATION_TITLE_PREFIX: &str = "[area-violation]";
pub const DRIFT_WARN_TITLE_PREFIX: &str = "[drift]";

const FAILING_CHECK_CONCLUSIONS: &[&str] = &[
    "failure",
    "timed_out",
    "cancelled",
    "action_required",
    "stale",
];
const PASSING_CHECK_CONCLUSIONS: &[&str] = &["success", "neutral", "skipped"];
const DRIFT_CONFLICT_STATES: &[&str] = &["dirty", "conflicting"];
const MAX_REPO_FILE_BYTES: usize = 64 * 1024;
const LIST_PAGE_SIZE: usize = 100;
const MAX_LIST_PAGES: usize = 30;
/// How long a settled drift or violation thread keeps the sync from asking the same again.
const AUTO_THREAD_QUIET_MS: i64 = 24 * 60 * 60 * 1000;

const CROCKFORD_BASE32: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/// Error returned by [`GitHubClient`] requests.
#[derive(Debug, Clone)]
pub struct GitHubError {
    pub status_code: u16,
    pub url: String,
    pub message: String,
}

impl std::fmt::Display for GitHubError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "GitHub API error {} for {}: {}",
            self.status_code, self.url, self.message
        )
    }
}

impl std::error::Error for GitHubError {}

enum StepError {
    GitHub(GitHubError),
    Other(String),
}

impl StepError {
    fn status_code(&self) -> Option<u16> {
        match self {
            Self::GitHub(e) => Some(e.status_code),
            Self::Other(_) => None,
        }
    }

    fn message(&self) -> String {
        match self {
            Self::GitHub(e) => e.to_string(),
            Self::Other(s) => s.clone(),
        }
    }

    fn is_repo_access_error(&self) -> bool {
        matches!(self, Self::GitHub(e) if matches!(e.status_code, 401 | 403 | 404))
    }

    fn to_json_entry(&self, repo: &str, scope: Option<&str>, area: Option<&AreaRow>) -> Value {
        let mut obj = serde_json::Map::new();
        if let Some(a) = area {
            obj.insert("area_id".into(), json!(a.area_id));
            obj.insert("branch".into(), json!(a.branch));
        }
        if let Some(sc) = scope {
            obj.insert("scope".into(), json!(sc));
        }
        obj.insert("repo".into(), json!(repo));
        if let Some(code) = self.status_code() {
            obj.insert("status_code".into(), json!(code));
        }
        obj.insert("error".into(), json!(self.message()));
        Value::Object(obj)
    }
}

impl From<GitHubError> for StepError {
    fn from(e: GitHubError) -> Self {
        Self::GitHub(e)
    }
}

enum BranchLookup {
    Found(Value),
    /// GitHub explicitly reported only the branch is missing (`"Branch not found"`).
    BranchMissing,
    /// HTTP 404 with a generic message (e.g., `"Not Found"`), which may mean repo 404.
    AmbiguousNotFound,
}

fn normalize_posix_path(value: &str) -> String {
    let mut p = value.trim().replace('\\', "/");
    while let Some(rest) = p.strip_prefix("./") {
        p = rest.to_string();
    }
    p = p.trim_start_matches('/').to_string();
    while p.contains("//") {
        p = p.replace("//", "/");
    }
    p
}

/// Match a single path segment against a wildcard pattern supporting `*` and `?`.
fn wildcard_match_segment(text: &str, pattern: &str) -> bool {
    let t: Vec<char> = text.chars().collect();
    let p: Vec<char> = pattern.chars().collect();
    let (mut ti, mut pi) = (0usize, 0usize);
    let mut star_pi: Option<usize> = None;
    let mut star_ti: usize = 0;

    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            ti += 1;
            pi += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_pi = Some(pi);
            star_ti = ti;
            pi += 1;
        } else if let Some(sp) = star_pi {
            pi = sp + 1;
            star_ti += 1;
            ti = star_ti;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

/// Match path segments against pattern segments (supports `**`, `*`, `?`).
fn match_segments(path_segs: &[&str], pat_segs: &[&str]) -> bool {
    if pat_segs.is_empty() {
        return path_segs.is_empty();
    }
    if pat_segs[0] == "**" {
        if match_segments(path_segs, &pat_segs[1..]) {
            return true;
        }
        if !path_segs.is_empty() {
            return match_segments(&path_segs[1..], pat_segs);
        }
        return false;
    }
    if path_segs.is_empty() {
        return false;
    }
    if wildcard_match_segment(path_segs[0], pat_segs[0]) {
        match_segments(&path_segs[1..], &pat_segs[1..])
    } else {
        false
    }
}

/// Match a repository-relative POSIX path against an area scope glob.
///
/// Mirrors `teamd/github_sync.py`:
/// - `**` and `**/*` match everything.
/// - Patterns ending with `/**` match the directory prefix and all descendants.
/// - Other patterns follow `PurePosixPath.match` right-aligned segment semantics
///   with `*` and `?` wildcards.
pub fn match_scope_glob(path: &str, pattern: &str) -> bool {
    let norm_path = normalize_posix_path(path);
    let norm_pattern = normalize_posix_path(pattern);
    if norm_path.is_empty() || norm_pattern.is_empty() {
        return false;
    }

    if norm_pattern == "**" || norm_pattern == "**/*" {
        return true;
    }

    if let Some(prefix_raw) = norm_pattern.strip_suffix("/**") {
        let prefix = prefix_raw.trim_end_matches('/');
        if prefix.is_empty() {
            return true;
        }
        return norm_path == prefix
            || (norm_path.starts_with(prefix)
                && norm_path.as_bytes().get(prefix.len()) == Some(&b'/'));
    }

    let path_segs: Vec<&str> = norm_path.split('/').collect();
    let pat_segs: Vec<&str> = norm_pattern.split('/').collect();

    if pat_segs.contains(&"**") {
        return match_segments(&path_segs, &pat_segs);
    }

    if pat_segs.len() > path_segs.len() {
        return false;
    }

    // Python PurePosixPath.match matches relative patterns from the right.
    let offset = path_segs.len() - pat_segs.len();
    path_segs[offset..]
        .iter()
        .zip(pat_segs.iter())
        .all(|(ps, gs)| wildcard_match_segment(ps, gs))
}

/// Return changed file paths that fall outside all declared `scope_globs`.
pub fn find_area_violations(changed_files: &[String], scope_globs: &[String]) -> Vec<String> {
    let globs: Vec<&str> = scope_globs
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect();

    let mut violations = Vec::new();
    for raw in changed_files {
        let path_str = raw.trim();
        if path_str.is_empty() {
            continue;
        }
        if globs.is_empty() || !globs.iter().any(|g| match_scope_glob(path_str, g)) {
            violations.push(path_str.to_string());
        }
    }
    violations
}

/// Summarize GitHub check-runs entries into `passing | failing | pending | unknown`.
pub fn summarize_check_runs(runs: &[Value]) -> String {
    if runs.is_empty() {
        return "unknown".to_string();
    }

    let mut has_pending = false;
    let mut has_unknown = false;

    for run in runs {
        let Some(obj) = run.as_object() else {
            continue;
        };
        let status = obj
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_ascii_lowercase();
        let conclusion = obj
            .get("conclusion")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_ascii_lowercase();

        if FAILING_CHECK_CONCLUSIONS.contains(&conclusion.as_str()) {
            return "failing".to_string();
        }
        if status != "completed" || conclusion.is_empty() {
            has_pending = true;
        } else if !PASSING_CHECK_CONCLUSIONS.contains(&conclusion.as_str()) {
            has_unknown = true;
        }
    }

    if has_pending {
        "pending".to_string()
    } else if has_unknown {
        "unknown".to_string()
    } else {
        "passing".to_string()
    }
}

fn percent_encode_path(input: &str, keep_slash: bool) -> String {
    let mut out = String::with_capacity(input.len());
    for &b in input.as_bytes() {
        let safe = b.is_ascii_alphanumeric()
            || matches!(b, b'-' | b'_' | b'.' | b'~')
            || (keep_slash && b == b'/');
        if safe {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{:02X}", b));
        }
    }
    out
}

fn base64_value(byte: u8) -> Option<u32> {
    match byte {
        b'A'..=b'Z' => Some((byte - b'A') as u32),
        b'a'..=b'z' => Some((byte - b'a' + 26) as u32),
        b'0'..=b'9' => Some((byte - b'0' + 52) as u32),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

/// Decode RFC 4648 standard base64, ignoring the ASCII whitespace emitted by GitHub (`\n`, `\r`, and spaces).
fn decode_base64_standard(input: &str, max_bytes: usize) -> Result<Vec<u8>, String> {
    let clean: Vec<u8> = input
        .bytes()
        .filter(|b| !matches!(b, b'\n' | b'\r' | b' '))
        .collect();
    if clean.is_empty() {
        return Ok(Vec::new());
    }
    if clean.len() % 4 != 0 {
        return Err("base64 length is not a multiple of 4".to_string());
    }

    let chunk_count = clean.len() / 4;
    let mut out = Vec::new();
    for (chunk_index, chunk) in clean.chunks(4).enumerate() {
        let padding = chunk.iter().filter(|&&b| b == b'=').count();
        if padding > 2 {
            return Err("base64 has too much padding".to_string());
        }
        if padding > 0 && chunk_index + 1 != chunk_count {
            return Err("base64 padding appears before the final chunk".to_string());
        }
        if padding > 0 && !chunk.iter().skip(4 - padding).all(|&b| b == b'=') {
            return Err("base64 padding is not contiguous at the end".to_string());
        }

        let data_len = 4 - padding;
        if data_len < 2 {
            return Err("base64 final chunk has too little data".to_string());
        }

        let mut values = [0u32; 4];
        for (i, &byte) in chunk.iter().enumerate().take(data_len) {
            values[i] = base64_value(byte)
                .ok_or_else(|| format!("invalid base64 byte 0x{byte:02x}"))?;
        }
        if data_len == 2 && values[1] & 0x0f != 0 {
            return Err("base64 pad bits are non-zero".to_string());
        }
        if data_len == 3 && values[2] & 0x03 != 0 {
            return Err("base64 pad bits are non-zero".to_string());
        }

        let mut bits = 0u32;
        for value in values {
            bits = (bits << 6) | value;
        }
        let decoded = [
            ((bits >> 16) & 0xff) as u8,
            ((bits >> 8) & 0xff) as u8,
            (bits & 0xff) as u8,
        ];
        for byte in decoded.iter().take(data_len - 1) {
            if out.len() >= max_bytes {
                break;
            }
            out.push(*byte);
        }
    }

    Ok(out)
}

/// Minimal GitHub REST API client built on `ureq`.
#[derive(Debug, Clone)]
pub struct GitHubClient {
    pub token: String,
    pub base_url: String,
    pub timeout_sec: u64,
}

impl GitHubClient {
    pub fn new(
        token: impl Into<String>,
        base_url: impl Into<String>,
        timeout_sec: u64,
    ) -> Self {
        let base = base_url.into();
        let trimmed = if base.trim().is_empty() {
            "https://api.github.com".to_string()
        } else {
            base.trim_end_matches('/').to_string()
        };
        Self {
            token: token.into(),
            base_url: trimmed,
            timeout_sec: timeout_sec.max(1),
        }
    }

    fn agent(&self) -> ureq::Agent {
        ureq::AgentBuilder::new()
            .timeout(Duration::from_secs(self.timeout_sec))
            .build()
    }

    fn get_json(&self, path: &str, query: &[(&str, String)]) -> Result<Value, GitHubError> {
        let url = format!("{}{}", self.base_url, path);
        let agent = self.agent();
        let mut req = agent
            .get(&url)
            .set("Accept", "application/vnd.github+json")
            .set("User-Agent", "peers-team-teamd")
            .set("X-GitHub-Api-Version", "2022-11-28");
        if !self.token.is_empty() {
            req = req.set("Authorization", &format!("Bearer {}", self.token));
        }
        for (k, v) in query {
            req = req.query(k, v);
        }

        match req.call() {
            Ok(resp) => {
                let text = resp.into_string().map_err(|e| GitHubError {
                    status_code: 0,
                    url: url.clone(),
                    message: format!("failed reading response body: {e}"),
                })?;
                if text.trim().is_empty() {
                    return Ok(Value::Null);
                }
                serde_json::from_str(&text).map_err(|e| GitHubError {
                    status_code: 0,
                    url,
                    message: format!("invalid JSON response: {e}"),
                })
            }
            Err(ureq::Error::Status(code, resp)) => {
                let raw = resp.into_string().unwrap_or_default();
                let msg = serde_json::from_str::<Value>(&raw)
                    .ok()
                    .and_then(|v| v.get("message").and_then(Value::as_str).map(String::from))
                    .unwrap_or_else(|| {
                        if raw.trim().is_empty() {
                            format!("HTTP {code}")
                        } else {
                            raw.trim().to_string()
                        }
                    });
                Err(GitHubError {
                    status_code: code,
                    url,
                    message: msg,
                })
            }
            Err(ureq::Error::Transport(t)) => Err(GitHubError {
                status_code: 0,
                url,
                message: t.to_string(),
            }),
        }
    }

    fn lookup_branch(&self, repo: &str, branch: &str) -> Result<BranchLookup, GitHubError> {
        let enc_branch = percent_encode_path(branch, true);
        let path = format!("/repos/{repo}/branches/{enc_branch}");
        match self.get_json(&path, &[]) {
            Ok(v) if v.is_object() => Ok(BranchLookup::Found(v)),
            Ok(_) => Ok(BranchLookup::BranchMissing),
            Err(e) if e.status_code == 404 => {
                if e.message.to_ascii_lowercase().contains("branch not found") {
                    Ok(BranchLookup::BranchMissing)
                } else {
                    Ok(BranchLookup::AmbiguousNotFound)
                }
            }
            Err(e) => Err(e),
        }
    }

    /// `GET /repos/{repo}/branches/{branch}` — returns `Ok(None)` on HTTP 404.
    pub fn get_branch(&self, repo: &str, branch: &str) -> Result<Option<Value>, GitHubError> {
        match self.lookup_branch(repo, branch)? {
            BranchLookup::Found(v) => Ok(Some(v)),
            BranchLookup::BranchMissing | BranchLookup::AmbiguousNotFound => Ok(None),
        }
    }

    /// `GET /repos/{repo}/compare/{base}...{head}`.
    pub fn compare(&self, repo: &str, base: &str, head: &str) -> Result<Value, GitHubError> {
        let enc_base = percent_encode_path(base, true);
        let enc_head = percent_encode_path(head, true);
        let path = format!("/repos/{repo}/compare/{enc_base}...{enc_head}");
        let v = self.get_json(&path, &[])?;
        Ok(if v.is_object() { v } else { json!({}) })
    }

    /// `GET /repos/{repo}/pulls`.
    pub fn list_pulls(
        &self,
        repo: &str,
        head_branch: Option<&str>,
        state: &str,
    ) -> Result<Vec<Value>, GitHubError> {
        let mut query = vec![("state", state.to_string())];
        if let Some(branch) = head_branch {
            if !branch.is_empty() {
                let head = if branch.contains(':') {
                    branch.to_string()
                } else {
                    let owner = repo.split('/').next().unwrap_or("");
                    format!("{owner}:{branch}")
                };
                query.push(("head", head));
            }
        }
        let path = format!("/repos/{repo}/pulls");
        let v = self.get_json(&path, &query)?;
        Ok(v.as_array().cloned().unwrap_or_default())
    }

    /// The 100 pull requests of `repo` that changed last, open and closed.
    pub fn list_recent_pulls(&self, repo: &str) -> Result<Vec<Value>, GitHubError> {
        let query = [
            ("state", "all".to_string()),
            ("sort", "updated".to_string()),
            ("direction", "desc".to_string()),
            ("per_page", LIST_PAGE_SIZE.to_string()),
        ];
        let v = self.get_json(&format!("/repos/{repo}/pulls"), &query)?;
        Ok(v.as_array().cloned().unwrap_or_default())
    }

    /// `GET /repos/{repo}/pulls/{pr_number}`.
    pub fn get_pull(&self, repo: &str, pr_number: i64) -> Result<Value, GitHubError> {
        let path = format!("/repos/{repo}/pulls/{pr_number}");
        let v = self.get_json(&path, &[])?;
        Ok(if v.is_object() { v } else { json!({}) })
    }

    /// `GET /repos/{repo}/pulls/{pr_number}/files`.
    pub fn list_pull_files(&self, repo: &str, pr_number: i64) -> Result<Vec<Value>, GitHubError> {
        let path = format!("/repos/{repo}/pulls/{pr_number}/files");
        self.get_all_pages(&path, None)
    }

    /// Collect a paginated GitHub list. `list_key` names the array inside an object response.
    ///
    /// Stops at the first short page, or at [`MAX_LIST_PAGES`] (GitHub itself lists at most
    /// 3,000 files per pull request).
    fn get_all_pages(&self, path: &str, list_key: Option<&str>) -> Result<Vec<Value>, GitHubError> {
        let mut items: Vec<Value> = Vec::new();
        for page in 1..=MAX_LIST_PAGES {
            let query = [
                ("per_page", LIST_PAGE_SIZE.to_string()),
                ("page", page.to_string()),
            ];
            let data = self.get_json(path, &query)?;
            let batch = list_key
                .and_then(|key| data.get(key))
                .unwrap_or(&data)
                .as_array()
                .cloned()
                .unwrap_or_default();
            let last_page = batch.len() < LIST_PAGE_SIZE;
            items.extend(batch);
            if last_page {
                break;
            }
        }
        Ok(items)
    }

    /// `GET /repos/{repo}/commits/{ref}/check-runs` -> `passing|failing|pending|unknown`.
    pub fn list_check_runs(&self, repo: &str, git_ref: &str) -> Result<String, GitHubError> {
        let (status, _) = self.list_check_runs_detailed(repo, git_ref)?;
        Ok(status)
    }

    /// `GET /repos/{repo}/commits/{ref}/check-runs` -> aggregate status + detailed runs.
    ///
    /// Each detailed entry carries `{name, status, conclusion, url}` (UXI-R02).
    pub fn list_check_runs_detailed(
        &self,
        repo: &str,
        git_ref: &str,
    ) -> Result<(String, Vec<Value>), GitHubError> {
        let enc_ref = percent_encode_path(git_ref, false);
        let path = format!("/repos/{repo}/commits/{enc_ref}/check-runs");
        let runs = match self.get_all_pages(&path, Some("check_runs")) {
            Ok(v) => v,
            Err(e) if e.status_code == 404 => return Ok(("unknown".to_string(), Vec::new())),
            Err(e) => return Err(e),
        };
        let status = summarize_check_runs(&runs);
        let detailed: Vec<Value> = runs
            .iter()
            .filter_map(|run| {
                let obj = run.as_object()?;
                let name = obj
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                if name.is_empty() {
                    return None;
                }
                Some(json!({
                    "name": name,
                    "status": obj.get("status").and_then(Value::as_str).unwrap_or(""),
                    "conclusion": obj
                        .get("conclusion")
                        .and_then(Value::as_str)
                        .map(|s| s.to_string())
                        .unwrap_or_default(),
                    "url": obj
                        .get("html_url")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                }))
            })
            .collect();
        Ok((status, detailed))
    }

    /// `GET /repos/{repo}/contents/{file_path}` and decode a base64 file response.
    ///
    /// Returns `Ok(None)` when the path is absent or does not identify a regular file.
    pub fn get_repo_file_text(
        &self,
        repo: &str,
        file_path: &str,
    ) -> Result<Option<String>, GitHubError> {
        let enc_path = percent_encode_path(file_path, true);
        let path = format!("/repos/{repo}/contents/{enc_path}");
        let data = match self.get_json(&path, &[]) {
            Ok(v) => v,
            Err(e) if e.status_code == 404 => return Ok(None),
            Err(e) => return Err(e),
        };
        let Some(obj) = data.as_object() else {
            return Ok(None);
        };
        if obj.get("type").and_then(Value::as_str) != Some("file") {
            return Ok(None);
        }
        if obj.get("encoding").and_then(Value::as_str) != Some("base64") {
            return Ok(None);
        }
        let Some(content) = obj.get("content").and_then(Value::as_str) else {
            return Ok(None);
        };

        let decoded = decode_base64_standard(content, MAX_REPO_FILE_BYTES).map_err(|err| {
            GitHubError {
                status_code: 0,
                url: format!("{}{}", self.base_url, path),
                message: format!("invalid base64 content: {err}"),
            }
        })?;
        Ok(Some(String::from_utf8_lossy(&decoded).into_owned()))
    }
}

fn select_area_pr<'a>(pulls: &'a [Value], branch: &str) -> Option<&'a Value> {
    let mut matching: Vec<&Value> = Vec::new();
    for pr in pulls {
        if !pr.is_object() {
            continue;
        }
        if let Some(head_ref) = pr
            .get("head")
            .and_then(|h| h.get("ref"))
            .and_then(Value::as_str)
        {
            if !head_ref.is_empty() && head_ref != branch {
                continue;
            }
        }
        matching.push(pr);
    }

    let mut open_prs: Vec<&Value> = matching
        .iter()
        .copied()
        .filter(|p| {
            p.get("state")
                .and_then(Value::as_str)
                .unwrap_or("")
                .eq_ignore_ascii_case("open")
        })
        .collect();
    if !open_prs.is_empty() {
        open_prs.sort_by_key(|p| std::cmp::Reverse(p.get("number").and_then(Value::as_i64).unwrap_or(0)));
        return Some(open_prs[0]);
    }

    let mut merged_prs: Vec<&Value> = matching
        .iter()
        .copied()
        .filter(|p| {
            p.get("merged").and_then(Value::as_bool).unwrap_or(false)
                || p.get("merged_at")
                    .and_then(Value::as_str)
                    .map(|s| !s.is_empty())
                    .unwrap_or(false)
                || p.get("merge_commit_sha")
                    .and_then(Value::as_str)
                    .map(|s| !s.is_empty())
                    .unwrap_or(false)
        })
        .collect();
    if !merged_prs.is_empty() {
        merged_prs.sort_by_key(|p| std::cmp::Reverse(p.get("number").and_then(Value::as_i64).unwrap_or(0)));
        return Some(merged_prs[0]);
    }

    None
}

fn encode_base32(mut value: u128, len: usize) -> String {
    let mut chars = vec![b'0'; len];
    for i in (0..len).rev() {
        chars[i] = CROCKFORD_BASE32[(value & 31) as usize];
        value >>= 5;
    }
    String::from_utf8(chars).unwrap_or_default()
}

fn new_id(prefix: &str, ts_ms: i64) -> String {
    let ts = (ts_ms.max(0) as u128) & ((1u128 << 48) - 1);
    let mut rng = rand::thread_rng();
    let rand_bits: u128 = rng.gen::<u128>() & ((1u128 << 80) - 1);
    let ulid = format!("{}{}", encode_base32(ts, 10), encode_base32(rand_bits, 16));
    format!("{prefix}{ulid}")
}

#[allow(clippy::too_many_arguments)]
fn ensure_auto_thread(
    conn: &Connection,
    project_id: &str,
    area_id: &str,
    related_areas: &[String],
    kind: &str,
    severity: &str,
    title_prefix: &str,
    title: &str,
    body: &str,
    evidence_ref: Option<&str>,
    ts: i64,
) -> Result<Option<String>, rusqlite::Error> {
    let like_pattern = format!("{title_prefix}%");
    // A person who just settled this very pull request must not be asked again by the next sync.
    let quiet_since = ts - AUTO_THREAD_QUIET_MS;
    let existing: Option<String> = conn
        .query_row(
            "SELECT thread_id FROM threads
             WHERE project_id = ?1
               AND area_id = ?2
               AND kind = ?3
               AND (status IN ('open', 'needs_human')
                    OR (updated_at > ?5 AND EXISTS (
                        SELECT 1 FROM thread_comments c
                        WHERE c.thread_id = threads.thread_id
                          AND c.author = 'teamd' AND c.evidence_ref IS ?6)))
               AND title LIKE ?4
             LIMIT 1",
            params![project_id, area_id, kind, like_pattern, quiet_since, evidence_ref],
            |row| row.get(0),
        )
        .optional()?;
    if existing.is_some() {
        return Ok(None);
    }

    let thread_id = new_id("THR-", ts);
    let related_json = serde_json::to_string(related_areas).unwrap_or_else(|_| "[]".to_string());
    conn.execute(
        "INSERT INTO threads (
            thread_id, project_id, area_id, related_areas, milestone_id,
            task_id, kind, severity, status, title, created_by,
            created_at, updated_at
        ) VALUES (?1, ?2, ?3, ?4, NULL, NULL, ?5, ?6, 'needs_human', ?7, 'teamd', ?8, ?9)",
        params![
            thread_id,
            project_id,
            area_id,
            related_json,
            kind,
            severity,
            title,
            ts,
            ts
        ],
    )?;

    if !body.is_empty() {
        let comment_id = new_id("CMT-", ts);
        conn.execute(
            "INSERT INTO thread_comments (
                comment_id, thread_id, author, body, mentions, evidence_ref, created_at
            ) VALUES (?1, ?2, 'teamd', ?3, '[]', ?4, ?5)",
            params![comment_id, thread_id, body, evidence_ref, ts],
        )?;
    }

    Ok(Some(thread_id))
}

/// The `task_id:` line of a pull request body, as `teamd-area-check` reads it.
fn task_id_from_body(body: &str) -> Option<&str> {
    body.lines().find_map(|line| {
        let (key, value) = line.split_once(':')?;
        if !key.trim().eq_ignore_ascii_case("task_id") {
            return None;
        }
        let value = value.trim_start();
        let end = value
            .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '/' | '-')))
            .unwrap_or(value.len());
        Some(&value[..end]).filter(|id| !id.is_empty())
    })
}

/// Connect tasks with the pull requests that carry their work, and close the merged ones.
///
/// A pull request belongs to a task when its body names the task (`task_id:`) or its branch
/// is the task's own branch. Forks are ignored: anyone can open one and name any task.
/// Returns how many tasks were connected and how many were closed.
fn sync_task_pulls(
    conn: &Connection,
    project_id: &str,
    repo: &str,
    client: &GitHubClient,
    now_ms: i64,
) -> Result<(i64, i64), StepError> {
    let pulls = client.list_recent_pulls(repo)?;
    let db_err = |e: rusqlite::Error| StepError::Other(format!("DB error connecting pull requests: {e}"));

    // Newest first; for one task an open pull request counts more than a merged one.
    let mut chosen: HashMap<String, (bool, &Value)> = HashMap::new();
    for pull in &pulls {
        let head_repo = pull["head"]["repo"]["full_name"].as_str().unwrap_or("");
        let is_open = pull["state"] == "open";
        if !head_repo.eq_ignore_ascii_case(repo) || !(is_open || pull["merged_at"].is_string()) {
            continue;
        }
        let named = task_id_from_body(pull["body"].as_str().unwrap_or(""));
        let branch = pull["head"]["ref"].as_str().unwrap_or("");
        let task_id: Option<String> = conn
            .query_row(
                "SELECT task_id FROM tasks
                 WHERE project_id = ?1
                   AND (task_id = ?2
                        OR (branch = ?3 AND branch NOT IN
                            (SELECT branch FROM areas WHERE project_id = ?1)))
                 ORDER BY task_id = ?2 DESC, created_at DESC LIMIT 1",
                params![project_id, named, branch],
                |r| r.get(0),
            )
            .optional()
            .map_err(db_err)?;
        let Some(task_id) = task_id else { continue };
        let replaces = chosen.get(&task_id).is_none_or(|(open, _)| is_open && !open);
        if replaces {
            chosen.insert(task_id, (is_open, pull));
        }
    }

    let (mut linked, mut merged) = (0, 0);
    for (task_id, (is_open, pull)) in chosen {
        let Some(number) = pull["number"].as_i64() else { continue };
        let tx = conn.unchecked_transaction().map_err(db_err)?;
        let newly_linked = tx
            .execute(
                "UPDATE tasks SET pr_number = ?1, updated_at = ?2
                 WHERE task_id = ?3 AND pr_number IS NOT ?1
                   AND (pr_number IS NULL OR status NOT IN ('done', 'cancelled', 'human_closed'))",
                params![number, now_ms, task_id],
            )
            .map_err(db_err)?;
        if newly_linked > 0 {
            linked += 1;
            add_audit(&tx, &task_id, now_ms, "pr_linked", &json!({"pr_number": number}))
                .map_err(db_err)?;
        }
        if let (false, Some(sha)) = (is_open, pull["merge_commit_sha"].as_str()) {
            let closed = tx
                .execute(
                    "UPDATE tasks SET status = 'done', merge_sha = ?1, updated_at = ?2
                     WHERE task_id = ?3 AND status = 'verified'",
                    params![sha, now_ms, task_id],
                )
                .map_err(db_err)?;
            if closed > 0 {
                merged += 1;
                let mut detail = json!({
                    "from": "verified",
                    "to": "done",
                    "pr_number": number,
                    "merge_sha": sha,
                    "branch": pull["head"]["ref"],
                });
                annotate_merge_head_check(
                    &tx,
                    &task_id,
                    pull["head"]["sha"].as_str(),
                    sha,
                    now_ms,
                    &mut detail,
                );
                add_audit(&tx, &task_id, now_ms, "merged", &detail).map_err(db_err)?;
            }
        }
        tx.commit().map_err(db_err)?;
    }
    Ok((linked, merged))
}

fn add_audit(
    conn: &Connection,
    task_id: &str,
    now_ms: i64,
    event: &str,
    detail: &Value,
) -> Result<(), rusqlite::Error> {
    conn.execute(
        "INSERT INTO task_audit (task_id, at, actor, event, detail)
         VALUES (?1, ?2, 'teamd', ?3, ?4)",
        params![task_id, now_ms, event, detail.to_string()],
    )?;
    Ok(())
}

/// A project id with its [`sync_project_branches`] result.
pub type ProjectSync = (String, Result<Value, String>);

/// Synchronize every active project.
pub fn sync_all_projects(
    conn: &Connection,
    client: &GitHubClient,
) -> Result<Vec<ProjectSync>, rusqlite::Error> {
    let mut stmt =
        conn.prepare("SELECT project_id FROM projects WHERE status = 'active' ORDER BY project_id")?;
    let ids: Vec<String> = stmt.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?;
    Ok(ids
        .into_iter()
        .map(|id| {
            let result = sync_project_branches(conn, &id, client, teamd_core::db::now_ms());
            (id, result)
        })
        .collect())
}

/// Fetch and persist the remote `TODO.md` checkbox summary for a project.
///
/// Returns `Ok(None)` when the project has no repository or the remote file does not exist.
pub fn sync_project_remote_todos(
    conn: &Connection,
    project_id: &str,
    client: &GitHubClient,
    now_ms: i64,
) -> Result<Option<Value>, String> {
    sync_project_remote_todos_inner(conn, project_id, client, now_ms).map_err(|e| e.message())
}

fn sync_project_remote_todos_inner(
    conn: &Connection,
    project_id: &str,
    client: &GitHubClient,
    now_ms: i64,
) -> Result<Option<Value>, StepError> {
    let repo_opt: Option<String> = conn
        .query_row(
            "SELECT repo FROM projects WHERE project_id = ?1",
            params![project_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| StepError::Other(format!("DB error loading project {project_id}: {e}")))?;
    let Some(raw_repo) = repo_opt else {
        return Err(StepError::Other(format!("Project not found: {project_id}")));
    };
    let repo = raw_repo.trim();
    if repo.is_empty() {
        return Ok(None);
    }

    let Some(markdown) = client.get_repo_file_text(repo, "TODO.md")? else {
        return Ok(None);
    };

    let parsed = teamd_core::todo_scan::parse_markdown_todo_summary("github:TODO.md", &markdown);
    let mut value = serde_json::to_value(parsed)
        .map_err(|e| StepError::Other(format!("failed serializing remote TODO summary: {e}")))?;
    if let Some(obj) = value.as_object_mut() {
        obj.insert("source".into(), Value::from("github"));
    }
    let raw_json = serde_json::to_string(&value)
        .map_err(|e| StepError::Other(format!("failed encoding remote TODO summary: {e}")))?;
    teamd_core::db::save_project_remote_todos(conn, project_id, &raw_json, now_ms)
        .map_err(|e| StepError::Other(format!("DB error saving remote TODO summary: {e}")))?;

    Ok(Some(value))
}

struct AreaRow {
    area_id: String,
    name: String,
    branch: String,
    scope_globs: Vec<String>,
    head_sha: Option<String>,
}

/// Extract up to `max` most recent commits from a GitHub `compare` response,
/// newest-first (the API returns oldest-first).
fn extract_recent_commits_from_compare(cmp: &Value, max: usize) -> Vec<Value> {
    let Some(arr) = cmp.get("commits").and_then(Value::as_array) else {
        return Vec::new();
    };
    arr.iter()
        .rev()
        .take(max)
        .filter_map(|c| {
            let sha = c.get("sha").and_then(Value::as_str)?;
            if sha.is_empty() {
                return None;
            }
            let commit = c.get("commit");
            let message = commit
                .and_then(|cm| cm.get("message"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .lines()
                .next()
                .unwrap_or("")
                .trim()
                .to_string();
            let author = c
                .get("author")
                .and_then(|a| a.get("login"))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string())
                .or_else(|| {
                    commit
                        .and_then(|cm| cm.get("author"))
                        .and_then(|a| a.get("name"))
                        .and_then(Value::as_str)
                        .map(|s| s.to_string())
                })
                .unwrap_or_default();
            let date = commit
                .and_then(|cm| cm.get("author"))
                .and_then(|a| a.get("date"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            Some(json!({
                "sha": sha,
                "short_sha": sha.chars().take(7).collect::<String>(),
                "message": message,
                "author": author,
                "date": date,
                "url": c.get("html_url").and_then(Value::as_str).unwrap_or(""),
            }))
        })
        .collect()
}

/// Read up to 10 recent commits from the local repository via read-only
/// `git log` (no shell interpolation — `Command::new("git")` with explicit args).
pub fn local_git_recent_commits(local_path: &str, branch: &str) -> Option<Vec<Value>> {
    let trimmed = local_path.trim();
    if trimmed.is_empty() || !std::path::Path::new(trimmed).is_dir() {
        return None;
    }
    let branch_trimmed = branch.trim();
    if branch_trimmed.is_empty() {
        return None;
    }
    if !teamd_core::db::is_safe_git_branch_ref(branch_trimmed) {
        return Some(Vec::new());
    }
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(trimmed)
        .arg("log")
        .arg("-n")
        .arg("10")
        .arg("--format=%H%x1f%h%x1f%s%x1f%an%x1f%aI")
        .arg("--end-of-options")
        .arg(branch_trimmed)
        .arg("--")
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let commits: Vec<Value> = text
        .lines()
        .filter(|l| !l.trim().is_empty())
        .filter_map(|line| {
            let parts: Vec<&str> = line.split('\u{1f}').collect();
            if parts.len() < 5 {
                return None;
            }
            Some(json!({
                "sha": parts[0],
                "short_sha": parts[1],
                "message": parts[2],
                "author": parts[3],
                "date": parts[4],
                "url": Value::Null,
            }))
        })
        .collect();
    Some(commits)
}

/// Summarize a PR body into a compact plain-text summary: the first
/// non-empty lines, trimmed to at most `max_chars` characters.
fn summarize_pr_body(body: Option<&str>, max_chars: usize) -> Option<String> {
    let body = body?.trim();
    if body.is_empty() {
        return None;
    }
    let mut out = String::new();
    for line in body.lines() {
        let l = line.trim();
        if l.is_empty() {
            continue;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(l);
        if out.chars().count() >= max_chars {
            break;
        }
    }
    let mut trimmed: String = out.chars().take(max_chars).collect();
    if trimmed.chars().count() == max_chars {
        trimmed.push('…');
    }
    let trimmed = trimmed.trim().to_string();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

/// Build the top-N PR file entries, flagging files outside the area scope.
fn build_pr_file_entries(pr_files: &[Value], scope_globs: &[String], max: usize) -> Vec<Value> {
    pr_files
        .iter()
        .take(max)
        .filter_map(|f| {
            let obj = f.as_object()?;
            let filename = obj.get("filename").and_then(Value::as_str)?;
            let violation = !scope_globs
                .iter()
                .any(|g| match_scope_glob(filename, g.trim()));
            Some(json!({
                "filename": filename,
                "status": obj.get("status").and_then(Value::as_str).unwrap_or("modified"),
                "additions": obj.get("additions").and_then(Value::as_i64).unwrap_or(0),
                "deletions": obj.get("deletions").and_then(Value::as_i64).unwrap_or(0),
                "violation": violation,
            }))
        })
        .collect()
}

/// Synchronize all area branches of `project_id` against the GitHub REST API and update SQLite.
///
/// Returns `{project_id, ok, sync_error, synced_areas, drift_warnings, violations, linked_tasks, merged_tasks, errors, remote_todos}`.
pub fn sync_project_branches(
    conn: &Connection,
    project_id: &str,
    client: &GitHubClient,
    now_ms: i64,
) -> Result<Value, String> {
    let proj_opt: Option<(String, String, i64, String)> = conn
        .query_row(
            "SELECT repo, default_branch, drift_warn_n, local_path FROM projects WHERE project_id = ?1",
            params![project_id],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get::<_, Option<String>>(3)?.unwrap_or_default(),
                ))
            },
        )
        .optional()
        .map_err(|e| format!("DB error loading project {project_id}: {e}"))?;

    let Some((repo, raw_default_branch, drift_warn_n, local_path)) = proj_opt else {
        return Err(format!("Project not found: {project_id}"));
    };
    let default_branch = if raw_default_branch.trim().is_empty() {
        "main".to_string()
    } else {
        raw_default_branch
    };

    let mut stmt = conn
        .prepare(
            "SELECT area_id, name, branch, scope_globs, head_sha
             FROM areas WHERE project_id = ?1 ORDER BY created_at ASC",
        )
        .map_err(|e| format!("DB error preparing areas query: {e}"))?;

    let areas: Vec<AreaRow> = stmt
        .query_map(params![project_id], |row| {
            let globs_raw: String = row.get(3)?;
            let scope_globs: Vec<String> =
                serde_json::from_str(&globs_raw).unwrap_or_default();
            Ok(AreaRow {
                area_id: row.get(0)?,
                name: row.get(1)?,
                branch: row.get(2)?,
                scope_globs,
                head_sha: row.get(4)?,
            })
        })
        .map_err(|e| format!("DB error querying areas: {e}"))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("DB error reading area row: {e}"))?;

    let shared_area_id = areas
        .iter()
        .find(|a| a.name == "shared")
        .map(|a| a.area_id.clone());

    let mut synced_areas: i64 = 0;
    let mut drift_warnings: i64 = 0;
    let mut violations: i64 = 0;
    let mut merged_tasks: i64 = 0;
    let mut errors: Vec<Value> = Vec::new();
    let mut missing_branch_areas: Vec<&AreaRow> = Vec::new();

    for area in &areas {
        let area_res: Result<Option<(bool, bool, i64)>, StepError> = (|| {
            // 1. Check branch existence. Generic 404 ("Not Found") may mean the repo itself is
            // missing/inaccessible, so defer its DB update until `/pulls` confirms reachability.
            let branch_info = match client.lookup_branch(&repo, &area.branch)? {
                BranchLookup::Found(v) => v,
                BranchLookup::BranchMissing => {
                    conn.execute(
                        "UPDATE areas
                         SET branch_state = 'provisioned',
                             last_synced_at = ?1
                         WHERE area_id = ?2",
                        params![now_ms, area.area_id],
                    )
                    .map_err(|e| StepError::Other(format!("DB update failed: {e}")))?;
                    return Ok(Some((false, false, 0)));
                }
                BranchLookup::AmbiguousNotFound => return Ok(None),
            };

            let mut head_sha = branch_info
                .get("commit")
                .and_then(|c| c.get("sha"))
                .and_then(Value::as_str)
                .map(String::from)
                .or_else(|| area.head_sha.clone());

            // 2. Compare against default branch (also yields recent commits)
            let cmp_data = client.compare(&repo, &default_branch, &area.branch)?;
            let ahead_by = cmp_data.get("ahead_by").and_then(Value::as_i64).unwrap_or(0);
            let behind_by = cmp_data
                .get("behind_by")
                .and_then(Value::as_i64)
                .unwrap_or(0);
            let mut recent_commits = extract_recent_commits_from_compare(&cmp_data, 10);
            if recent_commits.is_empty() {
                // Safe read-only local git fallback (no shell interpolation)
                if let Some(local_commits) = local_git_recent_commits(&local_path, &area.branch) {
                    recent_commits = local_commits;
                }
            }

            // 3. Inspect PRs for this branch
            let pulls = client.list_pulls(&repo, Some(&area.branch), "all")?;
            let selected_pr = select_area_pr(&pulls, &area.branch);

            let mut open_pr_number: Option<i64> = None;
            let mut mergeable_state: Option<String> = None;
            let mut ci_status: Option<String> = None;
            let mut pr_merged = false;
            let mut merge_commit_sha: Option<String> = None;
            let mut pr_head_sha: Option<String> = None;
            let mut pr_number: Option<i64> = None;
            let mut pr_title: Option<String> = None;
            let mut pr_summary: Option<String> = None;
            let mut pr_additions: Option<i64> = None;
            let mut pr_deletions: Option<i64> = None;
            let mut pr_changed_files: Option<i64> = None;
            let mut pr_file_entries: Vec<Value> = Vec::new();
            let mut ci_checks: Vec<Value> = Vec::new();

            if let Some(sel) = selected_pr {
                if let Some(num) = sel.get("number").and_then(Value::as_i64) {
                    pr_number = Some(num);
                    let pr_detail = client.get_pull(&repo, num)?;
                    let pr_state = pr_detail
                        .get("state")
                        .and_then(Value::as_str)
                        .or_else(|| sel.get("state").and_then(Value::as_str))
                        .unwrap_or("")
                        .to_ascii_lowercase();

                    if let Some(sha) = pr_detail
                        .get("head")
                        .and_then(|h| h.get("sha"))
                        .and_then(Value::as_str)
                    {
                        if !sha.is_empty() {
                            head_sha = Some(sha.to_string());
                        }
                    }

                    let raw_ms = pr_detail
                        .get("mergeable_state")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .map(|s| s.to_ascii_lowercase())
                        .unwrap_or_else(|| "unknown".to_string());
                    mergeable_state = Some(raw_ms);

                    pr_merged = pr_detail
                        .get("merged")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    merge_commit_sha = pr_detail
                        .get("merge_commit_sha")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .map(String::from);
                    pr_head_sha = pr_detail
                        .get("head")
                        .and_then(|h| h.get("sha"))
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .map(String::from);

                    // UXI-R02: PR title / body summary / diff stats
                    pr_title = pr_detail
                        .get("title")
                        .and_then(Value::as_str)
                        .filter(|s| !s.trim().is_empty())
                        .map(|s| s.trim().to_string());
                    pr_summary = summarize_pr_body(
                        pr_detail.get("body").and_then(Value::as_str),
                        240,
                    );
                    pr_additions = pr_detail.get("additions").and_then(Value::as_i64);
                    pr_deletions = pr_detail.get("deletions").and_then(Value::as_i64);
                    pr_changed_files = pr_detail.get("changed_files").and_then(Value::as_i64);

                    if pr_state == "open" && !pr_merged {
                        open_pr_number = Some(num);
                    }
                }
            }

            // 4. Check CI runs for open PR (aggregate + detailed checks)
            if open_pr_number.is_some() {
                if let Some(ref sha) = head_sha {
                    let (agg, detailed) = client.list_check_runs_detailed(&repo, sha)?;
                    ci_status = Some(agg);
                    ci_checks = detailed;
                }
            }

            // 5. Area scope violation check on open PR (top 20 files)
            let mut violation_files: Vec<String> = Vec::new();
            let mut area_violation: i64 = 0;
            if let Some(open_num) = open_pr_number {
                let pr_files = client.list_pull_files(&repo, open_num)?;
                pr_file_entries = build_pr_file_entries(&pr_files, &area.scope_globs, 20);
                let changed_files: Vec<String> = pr_files
                    .iter()
                    .filter_map(|f| {
                        f.get("filename")
                            .and_then(Value::as_str)
                            .or_else(|| f.as_str())
                            .map(String::from)
                    })
                    .collect();
                violation_files = find_area_violations(&changed_files, &area.scope_globs);
                if !violation_files.is_empty() {
                    area_violation = 1;
                }
            }

            // 6. Determine branch_state
            let is_merged =
                pr_merged && merge_commit_sha.is_some() && open_pr_number.is_none();
            let is_conflict = mergeable_state
                .as_deref()
                .map(|s| DRIFT_CONFLICT_STATES.contains(&s))
                .unwrap_or(false);
            let is_drift = !is_merged && (behind_by >= drift_warn_n || is_conflict);

            let branch_state = if is_merged {
                "merged"
            } else if is_drift {
                "drift_warn"
            } else if open_pr_number.is_some()
                && ci_status.as_deref() == Some("passing")
                && mergeable_state.as_deref() == Some("clean")
                && area_violation == 0
            {
                "ready"
            } else if ahead_by > 0 || open_pr_number.is_some() {
                "active"
            } else {
                "provisioned"
            };

            // 7. Persist updates, auto-threads, and merged task transitions atomically
            let mut merged_count_for_area: i64 = 0;
            let tx = conn
                .unchecked_transaction()
                .map_err(|e| StepError::Other(format!("DB tx start failed: {e}")))?;

            tx.execute(
                "UPDATE areas
                 SET branch_state = ?1,
                     head_sha = ?2,
                     ahead_by = ?3,
                     behind_by = ?4,
                     open_pr_number = ?5,
                     ci_status = ?6,
                     mergeable_state = ?7,
                     area_violation = ?8,
                     last_synced_at = ?9
                 WHERE area_id = ?10",
                params![
                    branch_state,
                    head_sha,
                    ahead_by,
                    behind_by,
                    open_pr_number,
                    ci_status,
                    mergeable_state,
                    area_violation,
                    now_ms,
                    area.area_id,
                ],
            )
            .map_err(|e| StepError::Other(format!("DB update area failed: {e}")))?;

            // UXI-R01/R02: persist commit / PR / CI context (separate safe UPDATE)
            teamd_core::db::update_area_git_context(
                &tx,
                &area.area_id,
                Some(&recent_commits),
                pr_title.as_deref(),
                pr_summary.as_deref(),
                pr_additions,
                pr_deletions,
                pr_changed_files,
                Some(&pr_file_entries),
                Some(&ci_checks),
            )
            .map_err(|e| StepError::Other(format!("DB update area git context failed: {e}")))?;

            if area_violation == 1 {
                let mut related = vec![area.area_id.clone()];
                if let Some(ref sid) = shared_area_id {
                    if sid != &area.area_id {
                        related.push(sid.clone());
                    }
                }
                let files_bullet = violation_files
                    .iter()
                    .map(|f| format!("- {f}"))
                    .collect::<Vec<_>>()
                    .join("\n");
                let pr_num_str = open_pr_number
                    .map(|n| n.to_string())
                    .unwrap_or_default();
                let title = format!(
                    "{AREA_VIOLATION_TITLE_PREFIX} {} ({}) scope 밖 파일 변경",
                    area.name, area.branch
                );
                let body = format!(
                    "PR #{pr_num_str}에서 영역 '{}'의 허용 scope({}) 밖 파일 {}건이 변경되었습니다:\n{files_bullet}",
                    area.name,
                    area.scope_globs.join(", "),
                    violation_files.len()
                );
                let ev_ref = format!("pr:{pr_num_str}");
                ensure_auto_thread(
                    &tx,
                    project_id,
                    &area.area_id,
                    &related,
                    "blocker",
                    "critical",
                    AREA_VIOLATION_TITLE_PREFIX,
                    &title,
                    &body,
                    Some(&ev_ref),
                    now_ms,
                )
                .map_err(|e| StepError::Other(format!("DB create violation thread failed: {e}")))?;
            }

            if is_drift {
                let mut reasons = Vec::new();
                if behind_by >= drift_warn_n {
                    reasons.push(format!("behind_by={behind_by} >= drift_warn_n={drift_warn_n}"));
                }
                if is_conflict {
                    reasons.push(format!(
                        "mergeable_state={}",
                        mergeable_state.as_deref().unwrap_or("")
                    ));
                }
                let title = format!(
                    "{DRIFT_WARN_TITLE_PREFIX} {} ({}) 드리프트/충돌 경고",
                    area.name, area.branch
                );
                let body = format!(
                    "브랜치 `{}`가 `{default_branch}` 대비 동기화가 필요합니다 ({}, ahead_by={ahead_by}, behind_by={behind_by}).",
                    area.branch,
                    reasons.join(", ")
                );
                let ev_ref = match open_pr_number {
                    Some(n) => format!("pr:{n}"),
                    None => format!("compare:{default_branch}...{}", area.branch),
                };
                ensure_auto_thread(
                    &tx,
                    project_id,
                    &area.area_id,
                    &[area.area_id.clone()],
                    "risk",
                    "warn",
                    DRIFT_WARN_TITLE_PREFIX,
                    &title,
                    &body,
                    Some(&ev_ref),
                    now_ms,
                )
                .map_err(|e| StepError::Other(format!("DB create drift thread failed: {e}")))?;
            }

            if is_merged {
                if let (Some(pnum), Some(ref msha)) = (pr_number, merge_commit_sha) {
                    let task_ids: Vec<String> = {
                        let mut tstmt = tx
                            .prepare(
                                "SELECT task_id FROM tasks
                                 WHERE project_id = ?1
                                   AND pr_number = ?2
                                   AND status = 'verified'",
                            )
                            .map_err(|e| {
                                StepError::Other(format!("DB prepare verified tasks failed: {e}"))
                            })?;
                        let rows = tstmt
                            .query_map(params![project_id, pnum], |r| r.get::<_, String>(0))
                            .map_err(|e| {
                                StepError::Other(format!("DB query verified tasks failed: {e}"))
                            })?;
                        rows.collect::<Result<Vec<_>, _>>()
                            .map_err(|e| {
                                StepError::Other(format!("DB collect verified tasks failed: {e}"))
                            })?
                    };

                    for tid in task_ids {
                        tx.execute(
                            "UPDATE tasks
                             SET status = 'done',
                                 merge_sha = ?1,
                                 updated_at = ?2
                             WHERE task_id = ?3",
                            params![msha, now_ms, tid],
                        )
                        .map_err(|e| {
                            StepError::Other(format!("DB update task done failed: {e}"))
                        })?;

                        let mut detail_val = json!({
                            "from": "verified",
                            "to": "done",
                            "pr_number": pnum,
                            "merge_sha": msha,
                            "branch": area.branch,
                            "area_id": area.area_id,
                        });
                        annotate_merge_head_check(
                            &tx,
                            &tid,
                            pr_head_sha.as_deref(),
                            &msha,
                            now_ms,
                            &mut detail_val,
                        );
                        let detail = detail_val.to_string();

                        tx.execute(
                            "INSERT INTO task_audit (task_id, at, actor, event, detail)
                             VALUES (?1, ?2, 'teamd', 'merged', ?3)",
                            params![tid, now_ms, detail],
                        )
                        .map_err(|e| {
                            StepError::Other(format!("DB insert task_audit failed: {e}"))
                        })?;

                        merged_count_for_area += 1;
                    }
                }
            }

            tx.commit()
                .map_err(|e| StepError::Other(format!("DB commit failed: {e}")))?;
            Ok(Some((area_violation == 1, is_drift, merged_count_for_area)))
        })();

        match area_res {
            Ok(None) => missing_branch_areas.push(area),
            Ok(Some((has_violation, has_drift, merged_cnt))) => {
                synced_areas += 1;
                if has_violation {
                    violations += 1;
                }
                if has_drift {
                    drift_warnings += 1;
                }
                merged_tasks += merged_cnt;
            }
            Err(step_err) => {
                errors.push(step_err.to_json_entry(&repo, None, Some(area)));
            }
        }
    }

    let mut linked_tasks: i64 = 0;
    let mut skip_remote_todos = false;
    match sync_task_pulls(conn, project_id, &repo, client, now_ms) {
        Ok((linked, merged)) => {
            linked_tasks = linked;
            merged_tasks += merged;
            for area in missing_branch_areas {
                match conn.execute(
                    "UPDATE areas
                     SET branch_state = 'provisioned',
                         last_synced_at = ?1
                     WHERE area_id = ?2",
                    params![now_ms, area.area_id],
                ) {
                    Ok(_) => synced_areas += 1,
                    Err(e) => {
                        errors.push(
                            StepError::Other(format!("DB update failed: {e}"))
                                .to_json_entry(&repo, None, Some(area)),
                        );
                    }
                }
            }
        }
        Err(step_err) => {
            skip_remote_todos = step_err.is_repo_access_error();
            errors.push(step_err.to_json_entry(&repo, Some("pulls"), None));
            for area in missing_branch_areas {
                errors.push(step_err.to_json_entry(&repo, None, Some(area)));
            }
        }
    }

    let remote_todos = if skip_remote_todos {
        Value::Null
    } else {
        match sync_project_remote_todos_inner(conn, project_id, client, now_ms) {
            Ok(opt) => opt.unwrap_or(Value::Null),
            Err(step_err) => {
                errors.push(step_err.to_json_entry(&repo, Some("remote_todos"), None));
                Value::Null
            }
        }
    };

    let ok = errors.is_empty();
    let sync_error = if ok {
        Value::Null
    } else {
        let first = errors[0]["error"]
            .as_str()
            .unwrap_or("GitHub sync failed");
        if errors.len() > 1 {
            json!(format!("{first} (+{} more)", errors.len() - 1))
        } else {
            json!(first)
        }
    };

    Ok(json!({
        "project_id": project_id,
        "ok": ok,
        "sync_error": sync_error,
        "synced_areas": synced_areas,
        "drift_warnings": drift_warnings,
        "violations": violations,
        "linked_tasks": linked_tasks,
        "merged_tasks": merged_tasks,
        "errors": errors,
        "remote_todos": remote_todos,
    }))
}

fn annotate_merge_head_check(
    tx: &rusqlite::Connection,
    task_id: &str,
    pr_head_sha: Option<&str>,
    merge_sha: &str,
    now_ms: i64,
    detail: &mut Value,
) {
    let verified_head: Option<String> = tx
        .query_row(
            "SELECT target_head FROM evidence
             WHERE task_id = ?1 AND valid = 1 AND decision = 'pass'
               AND target_head IS NOT NULL AND TRIM(target_head) != ''
             ORDER BY received_at DESC LIMIT 1",
            [task_id],
            |r| r.get(0),
        )
        .optional()
        .ok()
        .flatten();
    let Some(vh) = verified_head else {
        return;
    };
    let matches_pr_head = pr_head_sha
        .is_some_and(|h| teamd_core::evidence::heads_match(Some(&vh), Some(h)));
    let matches_merge_sha = teamd_core::evidence::heads_match(Some(&vh), Some(merge_sha));
    if matches_pr_head || matches_merge_sha {
        if let Some(obj) = detail.as_object_mut() {
            obj.insert("verified_head".into(), json!(vh));
            obj.insert("code_changed_after_verify".into(), json!(false));
        }
        return;
    }
    let merged_ref = pr_head_sha.filter(|s| !s.is_empty()).unwrap_or(merge_sha);
    let short_vh: String = vh.chars().take(7).collect();
    let short_merged: String = merged_ref.chars().take(7).collect();
    if let Some(obj) = detail.as_object_mut() {
        obj.insert("verified_head".into(), json!(vh));
        obj.insert("merged_head".into(), json!(merged_ref));
        obj.insert("code_changed_after_verify".into(), json!(true));
    }
    let warn_text = format!(
        "경고: 검증한 코드({short_vh})와 병합된 코드({short_merged})가 다릅니다. 완료로 처리했지만 변경된 커밋을 확인해 주세요."
    );
    let comment_id = teamd_core::db::new_id("CMT-");
    let _ = tx.execute(
        "INSERT INTO task_comments (comment_id, task_id, author, body, mentions, evidence_ref, created_at, entry_kind)
         VALUES (?1, ?2, 'teamd', ?3, '[]', NULL, ?4, 'comment')",
        params![comment_id, task_id, warn_text, now_ms],
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http_proto::{HttpRequest, HttpResponse};
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::thread;

    const TEST_SCHEMA: &str = r#"
        CREATE TABLE projects (
            project_id TEXT PRIMARY KEY,
            name TEXT NOT NULL DEFAULT '',
            description TEXT NOT NULL DEFAULT '',
            repo TEXT NOT NULL UNIQUE,
            default_branch TEXT NOT NULL DEFAULT 'main',
            status TEXT NOT NULL DEFAULT 'active',
            deploy_env TEXT NOT NULL DEFAULT '',
            deploy_url TEXT NOT NULL DEFAULT '',
            ci_ready INTEGER NOT NULL DEFAULT 0,
            ruleset_ready INTEGER NOT NULL DEFAULT 0,
            drift_warn_n INTEGER NOT NULL DEFAULT 20,
            merge_strategy TEXT NOT NULL DEFAULT 'squash',
            created_at INTEGER NOT NULL,
            updated_at INTEGER,
            remote_todos_json TEXT NOT NULL DEFAULT '',
            remote_todos_synced_at INTEGER NOT NULL DEFAULT 0,
            local_path TEXT NOT NULL DEFAULT ''
        );
        CREATE TABLE areas (
            area_id TEXT PRIMARY KEY,
            project_id TEXT NOT NULL,
            name TEXT NOT NULL,
            scope_globs TEXT NOT NULL,
            branch TEXT NOT NULL,
            branch_mode TEXT NOT NULL DEFAULT 'two_tier',
            owner_host_id TEXT,
            base_commit TEXT NOT NULL,
            merge_order TEXT NOT NULL DEFAULT '[]',
            branch_state TEXT NOT NULL DEFAULT 'provisioned',
            head_sha TEXT,
            ahead_by INTEGER NOT NULL DEFAULT 0,
            behind_by INTEGER NOT NULL DEFAULT 0,
            open_pr_number INTEGER,
            ci_status TEXT,
            mergeable_state TEXT,
            area_violation INTEGER NOT NULL DEFAULT 0,
            last_synced_at INTEGER,
            approved_by TEXT,
            approved_at INTEGER,
            created_at INTEGER NOT NULL,
            recent_commits_json TEXT,
            pr_title TEXT,
            pr_summary TEXT,
            pr_additions INTEGER NOT NULL DEFAULT 0,
            pr_deletions INTEGER NOT NULL DEFAULT 0,
            pr_changed_files INTEGER NOT NULL DEFAULT 0,
            pr_files_json TEXT,
            ci_checks_json TEXT
        );
        CREATE TABLE tasks (
            task_id TEXT PRIMARY KEY,
            project_id TEXT NOT NULL,
            milestone_id TEXT,
            area_id TEXT NOT NULL,
            parent_task_id TEXT,
            title TEXT NOT NULL,
            priority TEXT NOT NULL DEFAULT 'P1',
            start_at INTEGER,
            due_at INTEGER,
            depends_on TEXT NOT NULL DEFAULT '[]',
            sort_order INTEGER NOT NULL DEFAULT 0,
            assignee_id TEXT,
            verifier_id TEXT,
            status TEXT NOT NULL DEFAULT 'queued',
            attempt INTEGER NOT NULL DEFAULT 0,
            broker_msg_id INTEGER,
            fork_id TEXT,
            target_head TEXT,
            branch TEXT,
            pr_number INTEGER,
            merge_sha TEXT,
            lease_until INTEGER,
            last_heartbeat INTEGER,
            reworks INTEGER NOT NULL DEFAULT 0,
            close_reason TEXT,
            created_by TEXT NOT NULL,
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL
        );
        CREATE TABLE task_audit (
            seq INTEGER PRIMARY KEY AUTOINCREMENT,
            task_id TEXT NOT NULL,
            at INTEGER NOT NULL,
            actor TEXT NOT NULL,
            event TEXT NOT NULL,
            detail TEXT
        );
        CREATE TABLE threads (
            thread_id TEXT PRIMARY KEY,
            project_id TEXT NOT NULL,
            area_id TEXT,
            related_areas TEXT NOT NULL DEFAULT '[]',
            milestone_id TEXT,
            task_id TEXT,
            kind TEXT NOT NULL,
            severity TEXT NOT NULL DEFAULT 'warn',
            status TEXT NOT NULL DEFAULT 'open',
            title TEXT NOT NULL,
            created_by TEXT NOT NULL,
            resolution TEXT,
            decided_by TEXT,
            decided_at INTEGER,
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL
        );
        CREATE TABLE thread_comments (
            comment_id TEXT PRIMARY KEY,
            thread_id TEXT NOT NULL,
            author TEXT NOT NULL,
            body TEXT NOT NULL,
            mentions TEXT NOT NULL DEFAULT '[]',
            evidence_ref TEXT,
            created_at INTEGER NOT NULL
        );
    "#;

    fn spawn_mock_github<F>(handler: F) -> (String, Arc<AtomicBool>, thread::JoinHandle<()>)
    where
        F: Fn(&HttpRequest) -> (u16, Value) + Send + Sync + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock github");
        let addr = listener.local_addr().unwrap();
        listener.set_nonblocking(true).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = stop.clone();

        let handle = thread::spawn(move || {
            while !stop_bg.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                        if let Ok(req) = HttpRequest::parse(&mut stream) {
                            let (status, body) = handler(&req);
                            let _ = HttpResponse::json(status, body).write_to(&mut stream);
                        }
                    }
                    Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(10));
                    }
                    Err(_) => break,
                }
            }
        });

        (format!("http://{addr}"), stop, handle)
    }

    const TODO_MARKDOWN: &str =
        "# TODO\n- [x] Remote done\n- [ ] Remote open\n```md\n- [ ] Fenced ignore\n```\n";
    const TODO_MARKDOWN_B64: &str =
        "IyBUT0RPCi0gW3hdIFJlbW90ZSBkb25lCi0gWyBdIFJlbW90ZSBvcGVuCmBgYG1kCi0g\nWyBdIEZlbmNlZCBpZ25vcmUKYGBgCg==\r\n";

    #[test]
    fn test_local_git_recent_commits_rejects_option_injection() {
        fn run_git(dir: &std::path::Path, args: &[&str]) {
            let status = std::process::Command::new("git")
                .current_dir(dir)
                .args(args)
                .status()
                .expect("spawn git");
            assert!(status.success(), "git {:?} failed with {status}", args);
        }

        let repo = std::env::temp_dir().join(format!("teamd-gitlog-test-{}", new_id("", 0)));
        let _ = std::fs::remove_dir_all(&repo);
        std::fs::create_dir_all(&repo).expect("create temp repo");
        run_git(&repo, &["init", "-q"]);
        std::fs::write(repo.join("file.txt"), "hello\n").expect("write file");
        run_git(&repo, &["add", "file.txt"]);
        run_git(
            &repo,
            &[
                "-c",
                "user.name=teamd-test",
                "-c",
                "user.email=teamd-test@example.com",
                "commit",
                "-q",
                "-m",
                "initial",
            ],
        );

        let repo_str = repo.to_string_lossy().to_string();
        let evil_path = std::env::temp_dir().join(format!("teamd-gitlog-evil-{}", new_id("", 0)));
        let injected = format!("--output={}", evil_path.display());
        let blocked = local_git_recent_commits(&repo_str, &injected)
            .expect("invalid branch refs must return an empty commit list");
        assert!(blocked.is_empty(), "injected branch must produce no commits");
        assert!(
            !evil_path.exists(),
            "git option injection created unexpected file: {}",
            evil_path.display()
        );

        let commits = local_git_recent_commits(&repo_str, "HEAD").expect("valid HEAD ref");
        assert_eq!(commits.len(), 1, "valid branch must still return the commit");
        assert_eq!(commits[0]["message"], "initial");

        let _ = std::fs::remove_dir_all(&repo);
        let _ = std::fs::remove_file(&evil_path);
    }

    #[test]
    fn scope_glob_and_check_runs_helpers() {
        assert!(match_scope_glob("crates/teamd/src/main.rs", "crates/teamd/**"));
        assert!(match_scope_glob("crates/teamd", "crates/teamd/**"));
        assert!(!match_scope_glob("crates/teamd-core/src/lib.rs", "crates/teamd/**"));
        assert!(match_scope_glob("src/app.rs", "*.rs"));
        assert!(match_scope_glob("src/a1.rs", "src/a?.rs"));
        assert!(!match_scope_glob("src/ab1.rs", "src/a?.rs"));

        let violations = find_area_violations(
            &[
                "crates/teamd/src/http_proto.rs".to_string(),
                "crates/teamd-core/src/lib.rs".to_string(),
            ],
            &["crates/teamd/**".to_string()],
        );
        assert_eq!(violations, vec!["crates/teamd-core/src/lib.rs"]);

        assert_eq!(summarize_check_runs(&[]), "unknown");
        assert_eq!(
            summarize_check_runs(&[
                json!({"status": "completed", "conclusion": "success"}),
                json!({"status": "completed", "conclusion": "skipped"}),
            ]),
            "passing"
        );
        assert_eq!(
            summarize_check_runs(&[
                json!({"status": "completed", "conclusion": "success"}),
                json!({"status": "in_progress", "conclusion": null}),
            ]),
            "pending"
        );
        assert_eq!(
            summarize_check_runs(&[
                json!({"status": "in_progress", "conclusion": null}),
                json!({"status": "completed", "conclusion": "failure"}),
            ]),
            "failing"
        );
    }

    #[test]
    fn base64_decoder_and_get_repo_file_text_handles_whitespace_caps_404_and_non_file() {
        assert_eq!(
            decode_base64_standard("aGVsbG8=", 1024).unwrap(),
            b"hello".to_vec()
        );
        assert_eq!(
            decode_base64_standard("aG Vs\r\nbG8=", 1024).unwrap(),
            b"hello".to_vec()
        );
        assert!(decode_base64_standard("aGVsbG8!", 1024).is_err());
        assert!(decode_base64_standard("aGVsbG8", 1024).is_err());

        let repeated = "QUJD".repeat(30_000);
        let capped = decode_base64_standard(&repeated, MAX_REPO_FILE_BYTES).unwrap();
        assert_eq!(capped.len(), MAX_REPO_FILE_BYTES);

        let (base_url, stop, handle) = spawn_mock_github(|req| match req.path.as_str() {
            "/repos/acme/demo/contents/TODO.md" => (
                200,
                json!({
                    "type": "file",
                    "encoding": "base64",
                    "content": TODO_MARKDOWN_B64,
                }),
            ),
            "/repos/acme/demo/contents/docs" => (200, json!([])),
            _ => (404, json!({"message": "not found"})),
        });
        let client = GitHubClient::new("ghp_test", base_url, 5);

        let text = client
            .get_repo_file_text("acme/demo", "TODO.md")
            .expect("get TODO.md")
            .expect("TODO.md text");
        assert_eq!(text, TODO_MARKDOWN);
        assert!(client
            .get_repo_file_text("acme/demo", "MISSING.md")
            .expect("missing file response")
            .is_none());
        assert!(client
            .get_repo_file_text("acme/demo", "docs")
            .expect("directory response")
            .is_none());

        stop.store(true, Ordering::Relaxed);
        let _ = handle.join();
    }

    #[test]
    fn sync_project_remote_todos_persists_and_list_projects_surfaces_github() {
        let conn = Connection::open_in_memory().unwrap();
        teamd_core::db::init_db(&conn).unwrap();
        teamd_core::db::create_project(
            &conn,
            &json!({
                "project_id": "proj-remote",
                "repo": "acme/demo",
                "name": "Remote Demo"
            }),
        )
        .expect("create project");

        let (base_url, stop, handle) = spawn_mock_github(|req| match req.path.as_str() {
            "/repos/acme/demo/contents/TODO.md" => (
                200,
                json!({
                    "type": "file",
                    "encoding": "base64",
                    "content": TODO_MARKDOWN_B64,
                }),
            ),
            _ => (404, json!({"message": "not found"})),
        });
        let client = GitHubClient::new("ghp_test", base_url, 5);

        let value = sync_project_remote_todos(&conn, "proj-remote", &client, 42_000)
            .expect("sync remote todos")
            .expect("remote todo value");
        assert_eq!(value["source"], "github");
        assert_eq!(value["done"], 1);
        assert_eq!(value["total"], 2);
        assert_eq!(value["pct"], 50);
        assert_eq!(value["sources"][0]["path"], "github:TODO.md");
        assert_eq!(value["open_items"], json!(["Remote open"]));

        let (stored_json, synced_at): (String, i64) = conn
            .query_row(
                "SELECT remote_todos_json, remote_todos_synced_at FROM projects WHERE project_id = 'proj-remote'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(synced_at, 42_000);
        let stored_value: Value = serde_json::from_str(&stored_json).unwrap();
        assert_eq!(stored_value["source"], "github");
        assert_eq!(stored_value["done"], 1);

        let projects = teamd_core::db::list_projects(&conn, false).expect("list projects");
        let project = projects
            .iter()
            .find(|p| p["project_id"] == "proj-remote")
            .expect("project in list");
        assert_eq!(project["summary"]["repo_todos"]["source"], "github");
        assert_eq!(project["summary"]["repo_todos"]["done"], 1);
        assert_eq!(project["summary"]["repo_todos"]["total"], 2);
        assert_eq!(
            project["summary"]["repo_todos"]["open_items"],
            json!(["Remote open"])
        );

        stop.store(true, Ordering::Relaxed);
        let _ = handle.join();
    }

    #[test]
    fn sync_project_branches_attaches_remote_todos_and_missing_file_is_null() {
        let conn = Connection::open_in_memory().unwrap();
        teamd_core::db::init_db(&conn).unwrap();
        teamd_core::db::create_project(
            &conn,
            &json!({
                "project_id": "proj-sync",
                "repo": "acme/demo",
                "name": "Sync Demo"
            }),
        )
        .expect("create sync project");
        conn.execute(
            "INSERT INTO areas (area_id, project_id, name, scope_globs, branch, base_commit, created_at)
             VALUES ('area-docs', 'proj-sync', 'docs', '[\"docs/**\"]', 'area/docs', 'base', 1000)",
            [],
        )
        .unwrap();
        teamd_core::db::create_project(
            &conn,
            &json!({
                "project_id": "proj-missing",
                "repo": "acme/missing",
                "name": "Missing TODO"
            }),
        )
        .expect("create missing project");

        let (base_url, stop, handle) = spawn_mock_github(|req| match req.path.as_str() {
            "/repos/acme/demo/branches/area/docs" => {
                (404, json!({"message": "branch not found"}))
            }
            "/repos/acme/demo/pulls" | "/repos/acme/missing/pulls" => (200, json!([])),
            "/repos/acme/demo/contents/TODO.md" => (
                200,
                json!({
                    "type": "file",
                    "encoding": "base64",
                    "content": TODO_MARKDOWN_B64,
                }),
            ),
            _ => (404, json!({"message": "not found"})),
        });
        let client = GitHubClient::new("ghp_test", base_url, 5);

        let summary = sync_project_branches(&conn, "proj-sync", &client, 55_000).expect("sync");
        assert_eq!(summary["synced_areas"], 1);
        assert_eq!(summary["errors"].as_array().unwrap().len(), 0);
        assert_eq!(summary["remote_todos"]["source"], "github");
        assert_eq!(summary["remote_todos"]["done"], 1);
        assert_eq!(summary["remote_todos"]["total"], 2);

        let missing_summary =
            sync_project_branches(&conn, "proj-missing", &client, 56_000).expect("sync missing");
        assert_eq!(missing_summary["synced_areas"], 0);
        assert_eq!(missing_summary["errors"].as_array().unwrap().len(), 0);
        assert!(missing_summary["remote_todos"].is_null());

        stop.store(true, Ordering::Relaxed);
        let _ = handle.join();
    }

    #[test]
    fn pull_files_and_check_runs_are_read_past_the_first_page() {
        let (base_url, stop, handle) = spawn_mock_github(|req| {
            assert_eq!(req.query_param("per_page"), Some("100"));
            let first_page = req.query_param("page") == Some("1");
            match req.path.as_str() {
                "/repos/acme/demo/pulls/7/files" if first_page => {
                    let files: Vec<Value> = (0..100)
                        .map(|i| json!({"filename": format!("web/file_{i}.js")}))
                        .collect();
                    (200, Value::Array(files))
                }
                "/repos/acme/demo/pulls/7/files" => (200, json!([{"filename": "Cargo.toml"}])),
                "/repos/acme/demo/commits/sha-7/check-runs" if first_page => {
                    let run = json!({"name": "ok", "status": "completed", "conclusion": "success"});
                    (200, json!({"total_count": 101, "check_runs": vec![run; 100]}))
                }
                "/repos/acme/demo/commits/sha-7/check-runs" => (
                    200,
                    json!({"total_count": 101, "check_runs": [
                        {"name": "late", "status": "completed", "conclusion": "failure"}
                    ]}),
                ),
                _ => (404, json!({"message": "not found"})),
            }
        });
        let client = GitHubClient::new("ghp_test", base_url, 5);

        let files = client.list_pull_files("acme/demo", 7).unwrap();
        assert_eq!(files.len(), 101);
        assert_eq!(files[100]["filename"], "Cargo.toml");

        let (status, runs) = client.list_check_runs_detailed("acme/demo", "sha-7").unwrap();
        assert_eq!(status, "failing");
        assert_eq!(runs.len(), 101);

        stop.store(true, Ordering::Relaxed);
        handle.join().unwrap();
    }

    #[test]
    fn sync_project_branches_handles_drift_violation_merged_and_404() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(TEST_SCHEMA).unwrap();

        conn.execute(
            "INSERT INTO projects (project_id, name, repo, default_branch, drift_warn_n, created_at)
             VALUES ('P-1', 'Demo', 'acme/demo', 'main', 5, 1000)",
            [],
        )
        .unwrap();

        // 4 areas:
        // A-1: drift_warn + area_violation (open PR #11)
        // A-2: merged PR #22 -> transitions verified task T-22 to done
        // A-3: missing branch (404) -> provisioned
        // A-4: shared area (also missing branch -> provisioned, included in related_areas for violation)
        conn.execute(
            "INSERT INTO areas (area_id, project_id, name, scope_globs, branch, base_commit, created_at)
             VALUES ('A-1', 'P-1', 'backend', '[\"crates/teamd/**\"]', 'area/backend', 'base1', 1001)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO areas (area_id, project_id, name, scope_globs, branch, base_commit, created_at)
             VALUES ('A-2', 'P-1', 'frontend', '[\"web/**\"]', 'area/frontend', 'base1', 1002)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO areas (area_id, project_id, name, scope_globs, branch, base_commit, branch_state, created_at)
             VALUES ('A-3', 'P-1', 'docs', '[\"docs/**\"]', 'area/docs', 'base1', 'active', 1003)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO areas (area_id, project_id, name, scope_globs, branch, base_commit, created_at)
             VALUES ('A-4', 'P-1', 'shared', '[\"shared/**\"]', 'area/shared', 'base1', 1004)",
            [],
        )
        .unwrap();

        conn.execute(
            "INSERT INTO tasks (task_id, project_id, area_id, title, status, pr_number, created_by, created_at, updated_at)
             VALUES ('T-22', 'P-1', 'A-2', 'UI polish', 'verified', 22, 'lead', 1000, 1000)",
            [],
        )
        .unwrap();

        let (base_url, stop, handle) = spawn_mock_github(|req| match req.path.as_str() {
            // Branches
            "/repos/acme/demo/branches/area/backend" => {
                (200, json!({"name": "area/backend", "commit": {"sha": "sha-be-1"}}))
            }
            "/repos/acme/demo/branches/area/frontend" => {
                (200, json!({"name": "area/frontend", "commit": {"sha": "sha-fe-1"}}))
            }
            "/repos/acme/demo/branches/area/docs" | "/repos/acme/demo/branches/area/shared" => {
                (404, json!({"message": "Branch not found"}))
            }
            // Compare
            "/repos/acme/demo/compare/main...area/backend" => {
                (200, json!({"ahead_by": 2, "behind_by": 7}))
            }
            "/repos/acme/demo/compare/main...area/frontend" => {
                (200, json!({"ahead_by": 0, "behind_by": 0}))
            }
            // Pulls list
            "/repos/acme/demo/pulls" => match req.query_param("head") {
                Some("acme:area/backend") => (
                    200,
                    json!([{"number": 11, "state": "open", "head": {"ref": "area/backend"}}]),
                ),
                Some("acme:area/frontend") => (
                    200,
                    json!([{"number": 22, "state": "closed", "merged_at": "2026-12-01T00:00:00Z", "merge_commit_sha": "merge-sha-22", "head": {"ref": "area/frontend"}}]),
                ),
                _ => (200, json!([])),
            },
            // PR detail
            "/repos/acme/demo/pulls/11" => (
                200,
                json!({
                    "number": 11,
                    "state": "open",
                    "merged": false,
                    "mergeable_state": "dirty",
                    "head": {"sha": "sha-be-pr11"}
                }),
            ),
            "/repos/acme/demo/pulls/22" => (
                200,
                json!({
                    "number": 22,
                    "state": "closed",
                    "merged": true,
                    "merge_commit_sha": "merge-sha-22",
                    "mergeable_state": "clean",
                    "head": {"sha": "sha-fe-pr22"}
                }),
            ),
            // Check runs
            "/repos/acme/demo/commits/sha-be-pr11/check-runs" => (
                200,
                json!({"check_runs": [{"status": "completed", "conclusion": "success"}]}),
            ),
            // PR files (contains out-of-scope file)
            "/repos/acme/demo/pulls/11/files" => (
                200,
                json!([
                    {"filename": "crates/teamd/src/http_proto.rs"},
                    {"filename": "Cargo.toml"}
                ]),
            ),
            _ => (404, json!({"message": "not found"})),
        });

        let client = GitHubClient::new("ghp_test", base_url, 5);
        let summary = sync_project_branches(&conn, "P-1", &client, 50_000).expect("sync 1");
        assert_eq!(summary["synced_areas"], 4);
        assert_eq!(summary["drift_warnings"], 1);
        assert_eq!(summary["violations"], 1);
        assert_eq!(summary["merged_tasks"], 1);
        assert_eq!(summary["errors"].as_array().unwrap().len(), 0);

        // Verify A-1: drift_warn + area_violation=1
        let (a1_state, a1_viol, a1_ci): (String, i64, Option<String>) = conn
            .query_row(
                "SELECT branch_state, area_violation, ci_status FROM areas WHERE area_id = 'A-1'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(a1_state, "drift_warn");
        assert_eq!(a1_viol, 1);
        assert_eq!(a1_ci.as_deref(), Some("passing"));

        // Verify A-2: merged, and T-22 -> done with merge_sha + audit
        let a2_state: String = conn
            .query_row(
                "SELECT branch_state FROM areas WHERE area_id = 'A-2'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(a2_state, "merged");

        let (t22_status, t22_sha): (String, Option<String>) = conn
            .query_row(
                "SELECT status, merge_sha FROM tasks WHERE task_id = 'T-22'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(t22_status, "done");
        assert_eq!(t22_sha.as_deref(), Some("merge-sha-22"));

        let audit_cnt: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM task_audit WHERE task_id = 'T-22' AND event = 'merged'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(audit_cnt, 1);

        // Verify A-3: 404 -> provisioned
        let a3_state: String = conn
            .query_row(
                "SELECT branch_state FROM areas WHERE area_id = 'A-3'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(a3_state, "provisioned");

        // Verify auto-threads created (1 blocker + 1 risk) and deduplicated on second sync
        let thr_cnt_1: i64 = conn
            .query_row("SELECT COUNT(*) FROM threads WHERE area_id = 'A-1'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(thr_cnt_1, 2);

        let _summary2 = sync_project_branches(&conn, "P-1", &client, 60_000).expect("sync 2");
        let thr_cnt_2: i64 = conn
            .query_row("SELECT COUNT(*) FROM threads WHERE area_id = 'A-1'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(thr_cnt_2, 2, "auto-threads must not duplicate on repeat sync");

        stop.store(true, Ordering::Relaxed);
        let _ = handle.join();
    }

    #[test]
    fn task_id_line_is_read_like_the_area_check_reads_it() {
        assert_eq!(task_id_from_body("Summary\r\nTask_ID:  T-5, done\r\n"), Some("T-5"));
        assert_eq!(task_id_from_body("about task_id: T-5"), None);
        assert_eq!(task_id_from_body("task_id:\nfork_id: F-1"), None);
    }

    #[test]
    fn sync_links_tasks_to_their_pull_requests_and_closes_merged_ones() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(TEST_SCHEMA).unwrap();
        conn.execute_batch(
            "INSERT INTO projects (project_id, name, repo, default_branch, created_at)
             VALUES ('P-1', 'Demo', 'acme/demo', 'main', 1000);
             INSERT INTO areas (area_id, project_id, name, scope_globs, branch, base_commit, created_at)
             VALUES ('A-1', 'P-1', 'docs', '[\"docs/**\"]', 'area/docs', 'base1', 1001);
             INSERT INTO tasks (task_id, project_id, area_id, title, status, branch, created_by, created_at, updated_at)
             VALUES ('T-1', 'P-1', 'A-1', 'named in the PR body', 'verified', NULL, 'lead', 1, 1),
                    ('T-2', 'P-1', 'A-1', 'own branch, PR open', 'running', 'task/T-2', 'lead', 1, 1),
                    ('T-3', 'P-1', 'A-1', 'merged without evidence', 'running', 'task/T-3', 'lead', 1, 1),
                    ('T-4', 'P-1', 'A-1', 'only on the area branch', 'verified', 'area/docs', 'lead', 1, 1),
                    ('T-5', 'P-1', 'A-1', 'named by a fork', 'verified', NULL, 'lead', 1, 1);",
        )
        .unwrap();

        let (base_url, stop, handle) = spawn_mock_github(|req| {
            if req.path != "/repos/acme/demo/pulls" || req.query_param("head").is_some() {
                return (404, json!({"message": "Not Found"}));
            }
            let pull = |number: i64, head: &str, from: &str, body: &str, merged: bool| {
                json!({
                    "number": number,
                    "state": if merged { "closed" } else { "open" },
                    "merged_at": if merged { json!("2026-12-01T00:00:00Z") } else { json!(null) },
                    "merge_commit_sha": format!("sha-{number}"),
                    "body": body,
                    "head": {"ref": head, "repo": {"full_name": from}},
                })
            };
            (
                200,
                json!([
                    pull(16, "patch-1", "stranger/demo", "task_id: T-5", true),
                    pull(15, "area/docs", "acme/demo", "", true),
                    pull(14, "task/T-3", "acme/demo", "", true),
                    pull(13, "task/T-2", "acme/demo", "", true),
                    pull(12, "task/T-2", "acme/demo", "", false),
                    pull(11, "fix/typo", "Acme/demo", "area: docs\ntask_id: T-1\n", true),
                ]),
            )
        });
        let client = GitHubClient::new("ghp_test", base_url, 5);

        let summary = sync_project_branches(&conn, "P-1", &client, 50_000).unwrap();
        assert_eq!(summary["errors"], json!([]));
        assert_eq!(summary["linked_tasks"], 3);
        assert_eq!(summary["merged_tasks"], 1);

        let mut stmt = conn
            .prepare("SELECT status, pr_number, merge_sha FROM tasks ORDER BY task_id")
            .unwrap();
        let tasks: Vec<(String, Option<i64>, Option<String>)> = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(
            tasks,
            [
                ("done".into(), Some(11), Some("sha-11".into())),
                // An open pull request counts more than an earlier merged one.
                ("running".into(), Some(12), None),
                // A merge is not evidence: the task still has to be verified.
                ("running".into(), Some(14), None),
                ("verified".into(), None, None),
                ("verified".into(), None, None),
            ]
        );

        // Nothing new on GitHub changes nothing here.
        let again = sync_project_branches(&conn, "P-1", &client, 60_000).unwrap();
        assert_eq!((&again["linked_tasks"], &again["merged_tasks"]), (&json!(0), &json!(0)));

        // Once the evidence is accepted, the next sync closes the already merged task.
        conn.execute("UPDATE tasks SET status = 'verified' WHERE task_id = 'T-3'", []).unwrap();
        let later = sync_project_branches(&conn, "P-1", &client, 70_000).unwrap();
        assert_eq!(later["merged_tasks"], 1);

        stop.store(true, Ordering::Relaxed);
        let _ = handle.join();
    }

    #[test]
    fn a_settled_auto_thread_is_not_reopened_by_the_next_sync() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(TEST_SCHEMA).unwrap();
        let open = |evidence_ref: &str, now: i64| {
            ensure_auto_thread(
                &conn,
                "P-1",
                "A-1",
                &[],
                "blocker",
                "critical",
                AREA_VIOLATION_TITLE_PREFIX,
                "[area-violation] docs",
                "files",
                Some(evidence_ref),
                now,
            )
            .unwrap()
        };
        let start = 10 * AUTO_THREAD_QUIET_MS;
        let first = open("pr:11", start).expect("first thread");
        conn.execute(
            "UPDATE threads SET status = 'resolved', updated_at = ?1 WHERE thread_id = ?2",
            params![start + 1000, first],
        )
        .unwrap();

        assert_eq!(open("pr:11", start + 300_000), None, "asked again five minutes later");
        assert!(open("pr:12", start + 300_000).is_some(), "another pull request is new");
        conn.execute("UPDATE threads SET status = 'resolved'", []).unwrap();
        assert!(open("pr:11", start + 2 * AUTO_THREAD_QUIET_MS).is_some(), "still there a day later");
    }

    #[test]
    fn merge_head_check_warns_only_when_merged_commit_differs() {
        let conn = teamd_core::db::connect(std::path::Path::new(":memory:")).unwrap();
        teamd_core::db::init_db(&conn).unwrap();
        teamd_core::seed::seed_demo_data(&conn, false).unwrap();
        let host: String = conn.query_row("SELECT host_id FROM devices LIMIT 1", [], |r| r.get(0)).unwrap();
        conn.execute(
            "INSERT INTO evidence (
                evidence_id, idempotency_key, task_id, fork_id, fork_status,
                target_head, decision, producer_model, reporter_host_id, reporter_peer_id,
                verdict_sha256, payload_path, valid, reported_at, received_at
             ) VALUES ('EV-M1', 'k-m1', 'T-03', 'fk-1', 'ok', '1111111abcdef', 'pass', 'gpt', ?1, ?1, 's', '/tmp/x', 1, 1, 10)",
            [&host],
        )
        .unwrap();

        let mut same_detail = json!({"from": "verified", "to": "done"});
        annotate_merge_head_check(&conn, "T-03", Some("1111111abcdef999"), "9999999", 100, &mut same_detail);
        assert_eq!(same_detail["code_changed_after_verify"], false);
        let warn_cnt_same: i64 = conn
            .query_row("SELECT COUNT(*) FROM task_comments WHERE task_id = 'T-03' AND body LIKE '경고:%'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(warn_cnt_same, 0);

        let mut diff_detail = json!({"from": "verified", "to": "done"});
        annotate_merge_head_check(&conn, "T-03", Some("한글커밋테스트1234"), "3333333", 200, &mut diff_detail);
        assert_eq!(diff_detail["code_changed_after_verify"], true);
        assert_eq!(diff_detail["verified_head"], "1111111abcdef");
        assert_eq!(diff_detail["merged_head"], "한글커밋테스트1234");
        let warn_cnt_diff: i64 = conn
            .query_row("SELECT COUNT(*) FROM task_comments WHERE task_id = 'T-03' AND body LIKE '경고:%'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(warn_cnt_diff, 1);
    }

    #[test]
    fn sync_project_branches_reports_visible_error_on_401_403_and_repo_404() {
        for (status_code, msg) in [
            (401u16, "Bad credentials"),
            (403u16, "API rate limit exceeded"),
            (404u16, "Not Found"),
        ] {
            let conn = Connection::open_in_memory().unwrap();
            conn.execute_batch(TEST_SCHEMA).unwrap();
            conn.execute(
                "INSERT INTO projects (project_id, name, repo, default_branch, created_at)
                 VALUES ('P-ERR', 'Err Demo', 'acme/missing', 'main', 1000)",
                [],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO areas (area_id, project_id, name, scope_globs, branch, base_commit, branch_state, last_synced_at, created_at)
                 VALUES ('A-ERR', 'P-ERR', 'server', '[\"crates/teamd/**\"]', 'area/server', 'base1', 'active', 1234, 1001)",
                [],
            )
            .unwrap();

            let err_body = json!({"message": msg});
            let (base_url, stop, handle) = spawn_mock_github(move |_req| (status_code, err_body.clone()));
            let client = GitHubClient::new("bad_token", base_url, 5);

            let summary = sync_project_branches(&conn, "P-ERR", &client, 99_000)
                .expect("sync returns status payload instead of panicking");

            assert_eq!(
                summary["ok"], false,
                "status {status_code} must set ok=false, got {summary}"
            );
            let sync_error = summary["sync_error"]
                .as_str()
                .expect("sync_error must be a string on error");
            assert!(
                sync_error.contains(&status_code.to_string()),
                "status {status_code} sync_error should include code: {sync_error}"
            );
            assert_eq!(
                summary["synced_areas"], 0,
                "status {status_code} must not count failed area as synced"
            );

            let errors = summary["errors"].as_array().expect("errors array");
            assert!(!errors.is_empty(), "status {status_code} must populate errors");
            assert!(
                errors.iter().any(|e| {
                    e["repo"] == "acme/missing"
                        && e["status_code"] == status_code
                        && e["area_id"] == "A-ERR"
                        && e["branch"] == "area/server"
                }),
                "status {status_code} errors missing per-area detail: {errors:?}"
            );

            let (state, last_synced): (String, Option<i64>) = conn
                .query_row(
                    "SELECT branch_state, last_synced_at FROM areas WHERE area_id = 'A-ERR'",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .unwrap();
            assert_eq!(
                state, "active",
                "status {status_code} must not overwrite branch_state to provisioned"
            );
            assert_eq!(
                last_synced,
                Some(1234),
                "status {status_code} must not bump last_synced_at"
            );

            stop.store(true, Ordering::Relaxed);
            let _ = handle.join();
        }
    }

    #[test]
    fn sync_project_branches_records_remote_todos_403_as_sync_error() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(TEST_SCHEMA).unwrap();
        conn.execute(
            "INSERT INTO projects (project_id, name, repo, default_branch, created_at)
             VALUES ('P-TODO', 'Todo Err', 'acme/demo', 'main', 1000)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO areas (area_id, project_id, name, scope_globs, branch, base_commit, created_at)
             VALUES ('A-TODO', 'P-TODO', 'docs', '[\"docs/**\"]', 'area/docs', 'base1', 1001)",
            [],
        )
        .unwrap();

        let (base_url, stop, handle) = spawn_mock_github(|req| match req.path.as_str() {
            "/repos/acme/demo/branches/area/docs" => {
                (404, json!({"message": "Branch not found"}))
            }
            "/repos/acme/demo/pulls" => (200, json!([])),
            "/repos/acme/demo/contents/TODO.md" => {
                (403, json!({"message": "Resource not accessible by integration"}))
            }
            _ => (404, json!({"message": "Not Found"})),
        });
        let client = GitHubClient::new("ghp_test", base_url, 5);

        let summary = sync_project_branches(&conn, "P-TODO", &client, 55_000).expect("sync");
        assert_eq!(summary["ok"], false, "remote_todos 403 must set ok=false: {summary}");
        let sync_error = summary["sync_error"].as_str().expect("sync_error string");
        assert!(sync_error.contains("403"), "expected 403 in sync_error: {sync_error}");
        assert!(summary["remote_todos"].is_null());
        let errors = summary["errors"].as_array().expect("errors array");
        assert!(
            errors.iter().any(|e| {
                e["scope"] == "remote_todos"
                    && e["repo"] == "acme/demo"
                    && e["status_code"] == 403
            }),
            "expected remote_todos 403 error entry, got {errors:?}"
        );

        stop.store(true, Ordering::Relaxed);
        let _ = handle.join();
    }

    #[test]
    fn sync_project_branches_sets_ok_true_and_null_sync_error_on_clean_sync() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(TEST_SCHEMA).unwrap();
        conn.execute(
            "INSERT INTO projects (project_id, name, repo, default_branch, created_at)
             VALUES ('P-OK', 'OK Demo', 'acme/demo', 'main', 1000)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO areas (area_id, project_id, name, scope_globs, branch, base_commit, created_at)
             VALUES ('A-OK', 'P-OK', 'docs', '[\"docs/**\"]', 'area/docs', 'base1', 1001)",
            [],
        )
        .unwrap();

        let (base_url, stop, handle) = spawn_mock_github(|req| match req.path.as_str() {
            "/repos/acme/demo/branches/area/docs" => {
                (404, json!({"message": "Branch not found"}))
            }
            "/repos/acme/demo/pulls" => (200, json!([])),
            "/repos/acme/demo/contents/TODO.md" => (404, json!({"message": "Not Found"})),
            _ => (404, json!({"message": "Not Found"})),
        });
        let client = GitHubClient::new("ghp_test", base_url, 5);

        let summary = sync_project_branches(&conn, "P-OK", &client, 55_000).expect("sync");
        assert_eq!(summary["ok"], true);
        assert!(summary["sync_error"].is_null());
        assert_eq!(summary["synced_areas"], 1);
        assert_eq!(summary["errors"], json!([]));
        assert!(summary["remote_todos"].is_null());

        stop.store(true, Ordering::Relaxed);
        let _ = handle.join();
    }
}
