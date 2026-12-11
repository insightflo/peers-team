//! Central MCP Gateway: `ChaCha20-Poly1305` secret storage, 3-tier ACL
//! evaluation, upstream SSRF defense, and best-effort JSON-RPC forwarding.
//!
//! BB-10 invariants enforced here:
//! - Secrets are encrypted at rest with a fresh random 96-bit nonce per
//!   encryption and the owning `conn_id` as AEAD associated data (AAD), so
//!   cross-row ciphertext swapping always fails authentication.
//! - `list_mcp_connections` (teamd-core) is the ONLY shape that leaves this
//!   daemon for management responses; plaintext secrets never reach SQLite,
//!   HTTP, or MCP responses.
//! - Upstream URLs must pass `validate_upstream_mcp_url` (http/https only,
//!   no userinfo, no shell metacharacters, no cloud metadata endpoints).
//! - `evaluate_acl` implements the 3-tier precedence
//!   `(project, scope) > (project, "*") > ("*", "*")` with default-deny and
//!   deny-wins-over-allow semantics; destructive one-way tool patterns always
//!   demote to `RequireApproval` unless explicitly pre-approved by name.

use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, CHACHA20_POLY1305};
use ring::rand::{SecureRandom, SystemRandom};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

/// File name of the master key, stored next to the SQLite DB.
pub const MASTER_KEY_FILE: &str = "mcp-gateway.key";
/// Optional 64-hex master key override environment variable.
pub const MASTER_KEY_ENV: &str = "TEAMD_MCP_MASTER_KEY";

const KEY_LEN: usize = 32;
const NONCE_LEN: usize = 12;
const TAG_LEN: usize = 16;
const MASTER_KEY_HEX_LEN: usize = KEY_LEN * 2;
/// Upstream JSON-RPC forward timeout (per call).
pub const UPSTREAM_FORWARD_TIMEOUT: Duration = Duration::from_secs(15);

/// Built-in destructive one-way tool prefixes. Tools matching one of these are
/// never executed directly; they are demoted to an approval proposal unless a
/// matching ACL rule explicitly pre-approves the exact tool name.
pub const DESTRUCTIVE_TOOL_PREFIXES: &[&str] = &[
    "delete_",
    "drop_",
    "deploy_",
    "merge_",
    "force_push",
    "destroy_",
];

/// Cloud metadata endpoints that must never be reachable as upstream MCP URLs.
const CLOUD_METADATA_HOSTS: &[&str] = &[
    "169.254.169.254",
    "169.254.170.2",
    "metadata.google.internal",
    "fd00:ec2::254",
];

/// URL characters allowed by the SSRF validator (ASCII allowlist; `@` and
/// `&` are intentionally excluded so embedded credentials and shell-style
/// separators always fail).
const URL_ALLOWED_EXTRA: &[u8] = b":/.-_~?=%#[]";

// ---------------------------------------------------------------------------
// Minimal RFC 4648 base64 (standard alphabet, with padding)
// ---------------------------------------------------------------------------

const B64_ALPHABET: &[u8; 64] =
    b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn b64_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(B64_ALPHABET[(n >> 18) as usize & 63] as char);
        out.push(B64_ALPHABET[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            B64_ALPHABET[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            B64_ALPHABET[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

fn b64_decode(input: &str) -> Result<Vec<u8>, String> {
    let filtered: Vec<u8> = input
        .bytes()
        .filter(|b| !b.is_ascii_whitespace())
        .collect();
    if filtered.is_empty() {
        return Err("empty base64 input".to_string());
    }
    if filtered.len() % 4 != 0 || filtered.len() > 64 * 1024 {
        return Err("invalid base64 length".to_string());
    }
    let mut out = Vec::with_capacity(filtered.len() / 4 * 3);
    let mut seen_pad = 0usize;
    for chunk in filtered.chunks(4) {
        let mut n: u32 = 0;
        for (i, &c) in chunk.iter().enumerate() {
            let v = if c == b'=' {
                if i < 2 {
                    return Err("misplaced base64 padding".to_string());
                }
                seen_pad += 1;
                0
            } else {
                if seen_pad > 0 {
                    return Err("data after base64 padding".to_string());
                }
                match B64_ALPHABET.iter().position(|&a| a == c) {
                    Some(pos) => pos as u32,
                    None => return Err(format!("invalid base64 character: {}", c as char)),
                }
            };
            n = (n << 6) | v;
        }
        let pad = seen_pad;
        out.push((n >> 16) as u8);
        if pad < 2 {
            out.push((n >> 8) as u8);
        }
        if pad < 1 {
            out.push(n as u8);
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// GatewayKey: ChaCha20-Poly1305 master key with conn_id AAD
// ---------------------------------------------------------------------------

/// Master key for gateway secret encryption.
///
/// Loads or creates a 32-byte key at `<db_dir>/mcp-gateway.key` (hex encoded,
/// `0600` permissions on Unix), or uses the `TEAMD_MCP_MASTER_KEY` 64-hex
/// environment override. For `:memory:` databases the key is ephemeral and
/// never written to disk.
#[derive(Clone)]
pub struct GatewayKey {
    bytes: [u8; KEY_LEN],
    path: Option<PathBuf>,
}

impl GatewayKey {
    /// In-memory key that is never persisted (used for `:memory:` databases).
    pub fn ephemeral() -> Self {
        let mut bytes = [0u8; KEY_LEN];
        let rng = SystemRandom::new();
        rng.fill(&mut bytes)
            .expect("SystemRandom fill for 32 bytes cannot fail");
        Self { bytes, path: None }
    }

    /// Load or create the master key for the DB at `db_path`, honoring the
    /// `TEAMD_MCP_MASTER_KEY` environment override.
    pub fn load_or_create(db_path: &Path) -> Result<Self, String> {
        let env_raw = std::env::var(MASTER_KEY_ENV)
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty());
        Self::load_or_create_with_override(db_path, env_raw.as_deref())
    }

    /// Same as [`GatewayKey::load_or_create`] with an explicit master-key
    /// override value (used by tests to stay deterministic without touching
    /// process-global environment state).
    pub fn load_or_create_with_override(
        db_path: &Path,
        override_hex: Option<&str>,
    ) -> Result<Self, String> {
        if let Some(raw) = override_hex.map(str::trim).filter(|s| !s.is_empty()) {
            return Self::from_hex(raw);
        }
        if db_path.to_string_lossy() == ":memory:" {
            return Ok(Self::ephemeral());
        }
        let dir = match db_path.parent() {
            Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
            _ => PathBuf::from("."),
        };
        let path = dir.join(MASTER_KEY_FILE);
        if let Ok(existing) = std::fs::read_to_string(&path) {
            let key = Self::from_hex(existing.trim())?;
            restrict_permissions(&path)?;
            return Ok(key);
        }
        let mut bytes = [0u8; KEY_LEN];
        SystemRandom::new()
            .fill(&mut bytes)
            .map_err(|_| "system randomness unavailable".to_string())?;
        let key = Self { bytes, path: None };
        write_key_file(&path, &key.to_hex())?;
        Ok(Self {
            bytes,
            path: Some(path),
        })
    }

    /// Build a key from a 64-character hex string.
    pub fn from_hex(raw: &str) -> Result<Self, String> {
        let trimmed = raw.trim();
        if trimmed.len() != MASTER_KEY_HEX_LEN {
            return Err(format!(
                "master key must be exactly {MASTER_KEY_HEX_LEN} hex characters"
            ));
        }
        let decoded = hex::decode(trimmed)
            .map_err(|e| format!("master key is not valid hex: {e}"))?;
        let bytes: [u8; KEY_LEN] = decoded
            .try_into()
            .map_err(|_| "master key must decode to 32 bytes".to_string())?;
        Ok(Self { bytes, path: None })
    }

    /// Hex representation of the raw key (diagnostics only; never log secrets).
    fn to_hex(&self) -> String {
        hex::encode(self.bytes)
    }

    /// Path of the persisted key file, when the key is file-backed.
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    fn less_safe_key(&self) -> Result<LessSafeKey, String> {
        let unbound = UnboundKey::new(&CHACHA20_POLY1305, &self.bytes)
            .map_err(|_| "invalid gateway master key length".to_string())?;
        Ok(LessSafeKey::new(unbound))
    }

    /// Encrypt `plaintext` under the given AAD (the owning `conn_id`) with a
    /// fresh random 96-bit nonce. Returns `(ciphertext_b64, nonce_b64)`.
    pub fn encrypt_secret(
        &self,
        plaintext: &str,
        aad: &str,
    ) -> Result<(String, String), String> {
        let key = self.less_safe_key()?;
        let mut nonce_bytes = [0u8; NONCE_LEN];
        SystemRandom::new()
            .fill(&mut nonce_bytes)
            .map_err(|_| "system randomness unavailable".to_string())?;
        let mut in_out = plaintext.as_bytes().to_vec();
        key.seal_in_place_append_tag(
            Nonce::assume_unique_for_key(nonce_bytes),
            Aad::from(aad.as_bytes()),
            &mut in_out,
        )
        .map_err(|_| "ChaCha20-Poly1305 encryption failed".to_string())?;
        Ok((b64_encode(&in_out), b64_encode(&nonce_bytes)))
    }

    /// Decrypt a base64 ciphertext + nonce pair previously produced by
    /// [`GatewayKey::encrypt_secret`] with the SAME AAD (`conn_id`).
    ///
    /// Fails closed on tampering, wrong key, or wrong AAD (cross-row swap).
    pub fn decrypt_secret(
        &self,
        ciphertext_b64: &str,
        nonce_b64: &str,
        aad: &str,
    ) -> Result<String, String> {
        let key = self.less_safe_key()?;
        let mut in_out = b64_decode(ciphertext_b64)
            .map_err(|e| format!("invalid ciphertext base64: {e}"))?;
        let nonce_bytes = b64_decode(nonce_b64)
            .map_err(|e| format!("invalid nonce base64: {e}"))?;
        if nonce_bytes.len() != NONCE_LEN {
            return Err(format!("nonce must be {NONCE_LEN} bytes"));
        }
        if in_out.len() < TAG_LEN {
            return Err("ciphertext is shorter than the Poly1305 tag".to_string());
        }
        let plaintext_len = in_out.len() - TAG_LEN;
        let nonce = Nonce::try_assume_unique_for_key(&nonce_bytes)
            .map_err(|_| "invalid nonce".to_string())?;
        key.open_in_place(nonce, Aad::from(aad.as_bytes()), &mut in_out)
            .map_err(|_| {
                "gateway secret decryption failed (tampered, wrong key, or wrong conn_id AAD)"
                    .to_string()
            })?;
        in_out.truncate(plaintext_len);
        String::from_utf8(in_out)
            .map_err(|e| format!("decrypted secret is not valid UTF-8: {e}"))
    }
}

#[cfg(unix)]
fn restrict_permissions(path: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
        .map_err(|e| format!("chmod 0600 {}: {e}", path.display()))
}

#[cfg(not(unix))]
fn restrict_permissions(_path: &Path) -> Result<(), String> {
    Ok(())
}

#[cfg(unix)]
fn write_key_file(path: &Path, contents: &str) -> Result<(), String> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("create {}: {e}", parent.display()))?;
        }
    }
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)
        .map_err(|e| format!("write {}: {e}", path.display()))?;
    f.write_all(contents.as_bytes())
        .and_then(|_| f.write_all(b"\n"))
        .map_err(|e| format!("write {}: {e}", path.display()))?;
    Ok(())
}

#[cfg(not(unix))]
fn write_key_file(path: &Path, contents: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("create {}: {e}", parent.display()))?;
        }
    }
    std::fs::write(path, format!("{contents}\n"))
        .map_err(|e| format!("write {}: {e}", path.display()))
}

// ---------------------------------------------------------------------------
// SSRF defense for upstream MCP URLs
// ---------------------------------------------------------------------------

/// Strictly validate an upstream MCP endpoint URL.
///
/// Rules: `http://` or `https://` scheme only, non-empty host, no userinfo
/// (`user:pass@host`), no shell metacharacters / control characters /
/// whitespace, and no cloud metadata hosts (`169.254.169.254`,
/// `169.254.170.2`, `metadata.google.internal`, `fd00:ec2::254`).
pub fn validate_upstream_mcp_url(raw: &str) -> Result<String, String> {
    let url = raw.trim();
    if url.is_empty() {
        return Err("endpoint_url must not be empty.".to_string());
    }
    if url.len() > 2048 {
        return Err("endpoint_url must be <= 2048 characters.".to_string());
    }
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .ok_or_else(|| {
            "endpoint_url must start with http:// or https://.".to_string()
        })?;
    if rest.is_empty() || rest.starts_with('/') {
        return Err("endpoint_url must contain a host.".to_string());
    }

    // Character allowlist: rejects shell metacharacters ($ ` ; | & quotes,
    // parens, braces, backslash, angle brackets, control chars, whitespace).
    for b in url.bytes() {
        let allowed = b.is_ascii_alphanumeric() || URL_ALLOWED_EXTRA.contains(&b);
        if !allowed {
            return Err(format!(
                "endpoint_url contains disallowed character: {:?}",
                b as char
            ));
        }
    }

    // Authority runs until the first path/query/fragment separator.
    let authority_end = rest
        .find(['/', '?', '#'])
        .unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    if authority.is_empty() {
        return Err("endpoint_url must contain a host.".to_string());
    }
    if authority.contains('@') {
        return Err(
            "endpoint_url must not contain user credentials (user:pass@host).".to_string(),
        );
    }

    // Host extraction: bracketed IPv6 literal or host[:port].
    let host = if let Some(rest6) = authority.strip_prefix('[') {
        let end = rest6
            .find(']')
            .ok_or_else(|| "endpoint_url has an unterminated IPv6 host.".to_string())?;
        &rest6[..end]
    } else {
        match authority.rsplit_once(':') {
            Some((h, port)) if !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) => h,
            _ => authority,
        }
    };
    if host.is_empty() {
        return Err("endpoint_url must contain a host.".to_string());
    }
    let host_lower = host.to_ascii_lowercase();
    if CLOUD_METADATA_HOSTS.contains(&host_lower.as_str()) {
        return Err(format!(
            "endpoint_url points at a cloud metadata endpoint ({host}), which is forbidden."
        ));
    }

    Ok(url.to_string())
}

// ---------------------------------------------------------------------------
// 3-tier ACL evaluation
// ---------------------------------------------------------------------------

/// Outcome of evaluating the 3-tier gateway ACL for one tool call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AclDecision {
    /// Execute directly (optionally forwarding upstream with the secret).
    Allow,
    /// Allowed but gated: create an approval proposal instead of executing.
    RequireApproval { reason: String },
    /// Blocked; never execute. Default outcome when nothing allows the tool.
    Deny { reason: String },
}

/// Whether a single allow/deny/approval tool-list entry matches a tool name.
///
/// Supports the exact match, the `"*"` full wildcard, and a trailing
/// `"prefix*"` wildcard (e.g. `delete_*`).
fn tool_entry_matches(entry: &str, tool_name: &str) -> bool {
    if entry == "*" || entry == tool_name {
        return true;
    }
    if let Some(prefix) = entry.strip_suffix('*') {
        !prefix.is_empty() && tool_name.starts_with(prefix)
    } else {
        false
    }
}

/// Whether the tool matches a built-in destructive one-way pattern.
fn is_destructive_tool(tool_name: &str) -> bool {
    let lower = tool_name.to_ascii_lowercase();
    DESTRUCTIVE_TOOL_PREFIXES
        .iter()
        .any(|prefix| lower.starts_with(prefix))
}

fn tool_list_matches(entries: &[&str], tool_name: &str) -> bool {
    entries.iter().any(|e| tool_entry_matches(e, tool_name))
}

fn rule_str(rule: &Value, key: &str) -> String {
    rule.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("*")
        .to_string()
}

fn rule_tool_list<'a>(rule: &'a Value, key: &str) -> Vec<&'a str> {
    rule.get(key)
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

/// Evaluate the 3-tier gateway ACL for `(project_id, scope_id, tool_name)`.
///
/// - `rules` are the decoded `mcp_acl_rules` rows for the target connection
///   (project_id, scope_id, allow_tools, deny_tools, require_approval_tools).
/// - Specificity: `(project, scope)` exact > `(project, "*")` > `("*", scope)`
///   > `("*", "*")`; only rules at the highest applicable tier are applied.
/// - Default-deny when no applicable rule allows the tool.
/// - `deny_tools` ALWAYS wins over `allow_tools` within the applied tier.
/// - Allowed tools matching `require_approval_tools` or a built-in destructive
///   one-way pattern are demoted to `RequireApproval`, unless the tool name is
///   explicitly listed in `allow_tools` (explicit pre-approval).
pub fn evaluate_acl(
    rules: &[Value],
    project_id: &str,
    scope_id: &str,
    tool_name: &str,
) -> AclDecision {
    // Tier score: exact project (2) + exact scope (1); wildcard contributes 0.
    // (exact, exact) = 3 > (exact, wild) = 2 > (wild, exact) = 1 > (wild, wild) = 0,
    // which strictly respects (project, scope) > (project, "*") > ("*", "*").
    let mut best_tier: Option<i32> = None;
    let mut matching: Vec<&Value> = Vec::new();
    for rule in rules {
        let rule_project = rule_str(rule, "project_id");
        let rule_scope = rule_str(rule, "scope_id");
        let project_hit = rule_project == project_id || rule_project == "*";
        let scope_hit = rule_scope == scope_id || rule_scope == "*";
        if !(project_hit && scope_hit) {
            continue;
        }
        let tier = (rule_project != "*") as i32 * 2 + (rule_scope != "*") as i32;
        match best_tier {
            None => {
                best_tier = Some(tier);
                matching.push(rule);
            }
            Some(current) if tier > current => {
                best_tier = Some(tier);
                matching.clear();
                matching.push(rule);
            }
            Some(current) if tier == current => {
                matching.push(rule);
            }
            _ => {}
        }
    }

    let scope_label = if scope_id == "*" {
        "*".to_string()
    } else {
        scope_id.to_string()
    };
    let Some(tier) = best_tier else {
        return AclDecision::Deny {
            reason: format!(
                "no ACL rule covers project '{project_id}' scope '{scope_label}' (default deny)"
            ),
        };
    };

    let allow: Vec<&str> = matching
        .iter()
        .flat_map(|r| rule_tool_list(r, "allow_tools"))
        .collect();
    let deny: Vec<&str> = matching
        .iter()
        .flat_map(|r| rule_tool_list(r, "deny_tools"))
        .collect();
    let require_approval: Vec<&str> = matching
        .iter()
        .flat_map(|r| rule_tool_list(r, "require_approval_tools"))
        .collect();

    if tool_list_matches(&deny, tool_name) {
        return AclDecision::Deny {
            reason: format!(
                "tool '{tool_name}' is denied by an ACL rule (tier {tier}, project '{project_id}', scope '{scope_label}')"
            ),
        };
    }
    if !tool_list_matches(&allow, tool_name) {
        return AclDecision::Deny {
            reason: format!(
                "no ACL rule allows tool '{tool_name}' (tier {tier}, project '{project_id}', scope '{scope_label}'; default deny)"
            ),
        };
    }
    if tool_list_matches(&require_approval, tool_name) {
        return AclDecision::RequireApproval {
            reason: format!(
                "tool '{tool_name}' is listed in require_approval_tools and needs owner approval"
            ),
        };
    }
    if is_destructive_tool(tool_name) && !allow.contains(&tool_name) {
        return AclDecision::RequireApproval {
            reason: format!(
                "tool '{tool_name}' matches a destructive one-way pattern and needs owner approval"
            ),
        };
    }
    AclDecision::Allow
}

// ---------------------------------------------------------------------------
// Upstream JSON-RPC forwarding
// ---------------------------------------------------------------------------

static JSONRPC_ID: AtomicU64 = AtomicU64::new(1);

const MCP_ACCEPT_HEADER: &str = "application/json, text/event-stream";
const MCP_PROTOCOL_VERSION: &str = "2025-03-26";

/// Parse an upstream Streamable HTTP MCP response body, supporting both
/// `application/json` and `text/event-stream` (`event: message\ndata: {...}`)
/// per the MCP Streamable HTTP specification.
pub fn parse_mcp_response_body(content_type: &str, raw_body: &str) -> Result<Value, String> {
    let ct_lower = content_type.to_ascii_lowercase();
    let trimmed = raw_body.trim();
    if trimmed.is_empty() {
        return Err("upstream returned an empty response body".to_string());
    }
    let looks_sse = ct_lower.contains("text/event-stream")
        || trimmed.starts_with("event:")
        || trimmed.starts_with("data:");
    if !looks_sse {
        return serde_json::from_str::<Value>(trimmed)
            .map_err(|e| format!("upstream returned a non-JSON response: {e}"));
    }

    // Parse SSE frames separated by blank lines; concatenate consecutive `data:`
    // lines within each event per the EventSource specification.
    let mut events: Vec<String> = Vec::new();
    let mut cur_data: Vec<&str> = Vec::new();
    for raw_line in raw_body.lines() {
        let line = raw_line.trim_end_matches('\r');
        if line.is_empty() {
            if !cur_data.is_empty() {
                events.push(cur_data.join("\n"));
                cur_data.clear();
            }
            continue;
        }
        if line.starts_with(':') {
            continue;
        }
        if let Some(rest) = line.strip_prefix("data:") {
            cur_data.push(rest.strip_prefix(' ').unwrap_or(rest));
        }
    }
    if !cur_data.is_empty() {
        events.push(cur_data.join("\n"));
    }

    let mut last_json: Option<Value> = None;
    let mut last_rpc: Option<Value> = None;
    for payload in events {
        let p = payload.trim();
        if p.is_empty() || p == "[DONE]" {
            continue;
        }
        if let Ok(val) = serde_json::from_str::<Value>(p) {
            if val.get("result").is_some() || val.get("error").is_some() {
                last_rpc = Some(val.clone());
            }
            last_json = Some(val);
        }
    }
    last_rpc
        .or(last_json)
        .ok_or_else(|| "upstream SSE stream contained no JSON-RPC payload".to_string())
}

fn post_mcp_jsonrpc(
    endpoint: &str,
    payload: &Value,
    bearer_token: Option<&str>,
    session_id: Option<&str>,
) -> Result<(u16, Option<String>, Value), (Option<u16>, String)> {
    let mut req = ureq::post(endpoint)
        .timeout(UPSTREAM_FORWARD_TIMEOUT)
        .set("Accept", MCP_ACCEPT_HEADER)
        .set("Mcp-Protocol-Version", MCP_PROTOCOL_VERSION);
    if let Some(token) = bearer_token.map(str::trim).filter(|t| !t.is_empty()) {
        req = req.set("Authorization", &format!("Bearer {token}"));
    }
    if let Some(sid) = session_id.map(str::trim).filter(|s| !s.is_empty()) {
        req = req.set("Mcp-Session-Id", sid);
    }

    match req.send_json(payload.clone()) {
        Ok(resp) => {
            let status = resp.status();
            let content_type = resp.header("content-type").unwrap_or("").to_string();
            let resp_sid = resp
                .header("mcp-session-id")
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let raw = resp
                .into_string()
                .map_err(|e| (Some(status), format!("failed to read upstream response: {e}")))?;
            let parsed = parse_mcp_response_body(&content_type, &raw)
                .map_err(|e| (Some(status), e))?;
            Ok((status, resp_sid, parsed))
        }
        Err(ureq::Error::Status(status, resp)) => {
            let body = resp.into_string().unwrap_or_default();
            let excerpt: String = body.chars().take(300).collect();
            Err((
                Some(status),
                format!("upstream MCP endpoint returned HTTP {status}: {excerpt}"),
            ))
        }
        Err(e) => Err((None, format!("upstream MCP call failed: {e}"))),
    }
}

/// Forward a JSON-RPC 2.0 `tools/call` request to an upstream Streamable HTTP
/// MCP endpoint.
///
/// Sends `Accept: application/json, text/event-stream` and
/// `Mcp-Protocol-Version: 2025-03-26`, parses both raw JSON and SSE
/// (`text/event-stream`) responses, and automatically falls back to a one-shot
/// `initialize` handshake when a stateful server requires `Mcp-Session-Id`.
pub fn forward_upstream_tool_call(
    endpoint_url: &str,
    tool_name: &str,
    arguments: &Value,
    bearer_token: Option<&str>,
) -> Result<Value, String> {
    let endpoint = validate_upstream_mcp_url(endpoint_url)?;
    let id = JSONRPC_ID.fetch_add(1, Ordering::Relaxed);
    let payload = json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "tools/call",
        "params": {
            "name": tool_name,
            "arguments": if arguments.is_object() {
                arguments.clone()
            } else {
                json!({})
            },
        }
    });

    match post_mcp_jsonrpc(&endpoint, &payload, bearer_token, None) {
        Ok((status, _sid, body)) => Ok(json!({
            "status": "forwarded",
            "http_status": status,
            "response": body,
        })),
        Err((Some(400 | 404), err_msg))
            if err_msg.to_ascii_lowercase().contains("session")
                || err_msg.to_ascii_lowercase().contains("initialize") =>
        {
            let init_id = JSONRPC_ID.fetch_add(1, Ordering::Relaxed);
            let init_payload = json!({
                "jsonrpc": "2.0",
                "id": init_id,
                "method": "initialize",
                "params": {
                    "protocolVersion": MCP_PROTOCOL_VERSION,
                    "capabilities": {},
                    "clientInfo": {
                        "name": "peers-team-gateway",
                        "version": teamd_core::VERSION,
                    }
                }
            });
            let (_, sid, _) = post_mcp_jsonrpc(&endpoint, &init_payload, bearer_token, None)
                .map_err(|(_, init_err)| {
                    format!("{err_msg} (session initialize fallback failed: {init_err})")
                })?;
            let Some(sid) = sid else {
                return Err(err_msg);
            };
            let (status, _, body) =
                post_mcp_jsonrpc(&endpoint, &payload, bearer_token, Some(&sid))
                    .map_err(|(_, retry_err)| retry_err)?;
            Ok(json!({
                "status": "forwarded",
                "http_status": status,
                "response": body,
            }))
        }
        Err((_, err_msg)) => Err(err_msg),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEST_KEY_HEX: &str =
        "0a0b0c0d0e0f10111213141516171819202122232425262728292a2b2c2d2e2f";

    fn test_key() -> GatewayKey {
        GatewayKey::from_hex(TEST_KEY_HEX).expect("valid test key")
    }

    #[test]
    fn chacha20_poly1305_roundtrip_tamper_and_wrong_aad() {
        let key = test_key();
        let secret = "super-secret-bearer-token-42";
        let (ct, nonce) = key
            .encrypt_secret(secret, "MCPC-1")
            .expect("encrypt with conn AAD");

        // Round-trip with the SAME AAD succeeds.
        assert_eq!(
            key.decrypt_secret(&ct, &nonce, "MCPC-1").expect("decrypt"),
            secret
        );

        // Fresh random nonce per encryption.
        let (ct2, nonce2) = key.encrypt_secret(secret, "MCPC-1").unwrap();
        assert_ne!(nonce, nonce2, "nonce must be fresh per encryption");
        assert_ne!(ct, ct2);
        assert_eq!(key.decrypt_secret(&ct2, &nonce2, "MCPC-1").unwrap(), secret);

        // Tampered ciphertext (flip one byte) fails authentication.
        let mut raw = b64_decode(&ct).unwrap();
        let last = raw.len() - 1;
        raw[last] ^= 0x01;
        let tampered = b64_encode(&raw);
        let err = key.decrypt_secret(&tampered, &nonce, "MCPC-1").unwrap_err();
        assert!(err.contains("decryption failed"), "{err}");

        // Wrong AAD (cross-row ciphertext swap to another conn_id) fails.
        let err = key.decrypt_secret(&ct, &nonce, "MCPC-2").unwrap_err();
        assert!(err.contains("decryption failed"), "{err}");

        // Truncated / malformed inputs fail cleanly.
        assert!(key.decrypt_secret("AAAA", &nonce, "MCPC-1").is_err());
        assert!(key.decrypt_secret(&ct, "AAAA", "MCPC-1").is_err());
        assert!(key.decrypt_secret("", &nonce, "MCPC-1").is_err());
        assert!(key.decrypt_secret(&ct, "", "MCPC-1").is_err());

        // Distinct keys cannot decrypt each other's material.
        let other = GatewayKey::from_hex(&"ab".repeat(32)).unwrap();
        assert!(other.decrypt_secret(&ct, &nonce, "MCPC-1").is_err());
    }

    #[test]
    fn gateway_key_file_provisioning_and_env_override() {
        let dir = std::env::temp_dir().join(format!(
            "teamd_mcp_gw_key_test_{}_{}",
            std::process::id(),
            line!()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("teamd.db");
        let key_path = dir.join(MASTER_KEY_FILE);

        // Created on first load, hex-encoded, 0600 on Unix.
        let key = GatewayKey::load_or_create_with_override(&db_path, None).unwrap();
        assert!(key_path.is_file());
        let stored = std::fs::read_to_string(&key_path).unwrap();
        assert_eq!(stored.trim().len(), 64);
        assert_eq!(stored.trim(), key.to_hex());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&key_path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600, "key file must be chmod 0600");
        }

        // Reload yields the SAME key (no rotation on restart).
        let reloaded = GatewayKey::load_or_create_with_override(&db_path, None).unwrap();
        assert_eq!(reloaded.to_hex(), key.to_hex());

        // Env override: hex wins and no new file is written.
        let before = std::fs::read_to_string(&key_path).unwrap();
        let override_dir = dir.join("override");
        std::fs::create_dir_all(&override_dir).unwrap();
        let env_key = GatewayKey::load_or_create_with_override(
            &override_dir.join("teamd.db"),
            Some(TEST_KEY_HEX),
        )
        .unwrap();
        assert_eq!(env_key.to_hex(), TEST_KEY_HEX);
        assert!(!override_dir.join(MASTER_KEY_FILE).exists());
        assert_eq!(before.trim(), key.to_hex());

        // Invalid override fails closed.
        assert!(GatewayKey::load_or_create_with_override(
            &override_dir.join("teamd.db"),
            Some("not-hex!")
        )
        .is_err());
        assert!(GatewayKey::load_or_create_with_override(
            &override_dir.join("teamd.db"),
            Some("aabb")
        )
        .is_err());

        // :memory: databases get an ephemeral key that is never persisted.
        let mem = GatewayKey::load_or_create_with_override(Path::new(":memory:"), None)
            .unwrap();
        assert!(mem.path().is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ssrf_validator_accepts_https_and_blocks_metadata_userinfo_metachars() {
        // Accepts well-formed http(s) upstream MCP endpoints.
        assert_eq!(
            validate_upstream_mcp_url("https://mcp.example.com/mcp").unwrap(),
            "https://mcp.example.com/mcp"
        );
        assert_eq!(
            validate_upstream_mcp_url("  http://127.0.0.1:9331/mcp  ").unwrap(),
            "http://127.0.0.1:9331/mcp"
        );
        assert!(validate_upstream_mcp_url("https://host.example.com/mcp?session=1").is_ok());
        assert!(validate_upstream_mcp_url("https://host.example.com/mcp%20path").is_ok());
        assert!(validate_upstream_mcp_url("https://[2001:db8::1]/mcp").is_ok());

        // Non-http(s) schemes are rejected.
        assert!(validate_upstream_mcp_url("file:///etc/passwd").is_err());
        assert!(validate_upstream_mcp_url("ftp://mcp.example.com").is_err());
        assert!(validate_upstream_mcp_url("javascript:alert(1)").is_err());
        assert!(validate_upstream_mcp_url("gopher://x").is_err());
        assert!(validate_upstream_mcp_url("").is_err());
        assert!(validate_upstream_mcp_url("https://").is_err());

        // Cloud metadata endpoints are rejected (with ports and paths).
        for bad in [
            "http://169.254.169.254/latest/meta-data/",
            "http://169.254.169.254:80/latest/meta-data",
            "https://169.254.170.2/v2/credentials",
            "http://metadata.google.internal/computeMetadata/v1/",
            "http://metadata.google.internal:80/computeMetadata/v1/",
            "http://[fd00:ec2::254]/latest/meta-data/",
        ] {
            let err = validate_upstream_mcp_url(bad).unwrap_err();
            assert!(err.contains("metadata"), "{bad} -> {err}");
        }

        // Userinfo is rejected.
        assert!(validate_upstream_mcp_url("http://user:pass@mcp.example.com/mcp").is_err());
        assert!(validate_upstream_mcp_url("https://token@mcp.example.com/mcp").is_err());

        // Shell metacharacters / injection payloads are rejected.
        for bad in [
            "http://evil.com/$(whoami)",
            "http://evil.com/`id`",
            "http://evil.com/a;rm",
            "http://evil.com/a|b",
            "http://evil.com/a&b&c",
            "https://evil.com/'quoted'",
            "https://evil.com/\"quoted\"",
            "https://evil.com/a<b",
            "http://evil.com/a\\b",
            "http://ev il.com/mcp",
            "http://evil.com/m\ncp",
        ] {
            assert!(validate_upstream_mcp_url(bad).is_err(), "{bad} must be rejected");
        }
    }

    #[test]
    fn acl_three_tier_precedence_deny_wins_and_destructive_gates() {
        // 1. No rules at all -> default deny.
        assert_eq!(
            evaluate_acl(&[], "proj", "THR-1", "read_data"),
            AclDecision::Deny {
                reason: "no ACL rule covers project 'proj' scope 'THR-1' (default deny)"
                    .to_string()
            }
        );

        // 2. Bare ("*","*") allow rule permits a read tool.
        let global_allow = json!({
            "conn_id": "MCPC-1", "project_id": "*", "scope_id": "*",
            "allow_tools": ["*"], "deny_tools": [], "require_approval_tools": []
        });
        assert_eq!(
            evaluate_acl(&[global_allow.clone()], "proj", "THR-1", "read_data"),
            AclDecision::Allow
        );

        // 3. Specific (project, scope) tier outranks broader tiers.
        let rules = vec![
            json!({
                "conn_id": "MCPC-1", "project_id": "proj", "scope_id": "THR-1",
                "allow_tools": ["read_*"], "deny_tools": [], "require_approval_tools": []
            }),
            json!({
                "conn_id": "MCPC-1", "project_id": "*", "scope_id": "*",
                "allow_tools": [], "deny_tools": ["read_data"], "require_approval_tools": []
            }),
        ];
        // Most-specific tier allows; the broad deny is not applied.
        assert_eq!(
            evaluate_acl(&rules, "proj", "THR-1", "read_data"),
            AclDecision::Allow
        );
        // A different scope falls to the broad tier: no allow -> default deny.
        assert!(matches!(
            evaluate_acl(&rules, "proj", "THR-2", "read_data"),
            AclDecision::Deny { .. }
        ));

        // (project, "*") outranks ("*", "*"): specific deny beats broad allow.
        let rules = vec![
            json!({
                "conn_id": "MCPC-1", "project_id": "proj", "scope_id": "*",
                "allow_tools": [], "deny_tools": ["read_data"], "require_approval_tools": []
            }),
            global_allow.clone(),
        ];
        assert!(matches!(
            evaluate_acl(&rules, "proj", "THR-9", "read_data"),
            AclDecision::Deny { .. }
        ));
        // Outside 'proj' the broad allow applies again.
        assert_eq!(
            evaluate_acl(&rules, "other", "THR-9", "read_data"),
            AclDecision::Allow
        );

        // 4. deny_tools always wins over allow_tools within a tier.
        let rules = vec![
            json!({
                "conn_id": "MCPC-1", "project_id": "proj", "scope_id": "THR-1",
                "allow_tools": ["*"], "deny_tools": [], "require_approval_tools": []
            }),
            json!({
                "conn_id": "MCPC-1", "project_id": "proj", "scope_id": "*",
                "allow_tools": [], "deny_tools": ["drop_table"], "require_approval_tools": []
            }),
        ];
        // Specific tier (proj, THR-1) allows via "*"; the broader
        // (proj, "*") deny is outranked, so the destructive tool demotes to
        // an approval proposal rather than a hard deny.
        assert!(matches!(
            evaluate_acl(&rules, "proj", "THR-1", "drop_table"),
            AclDecision::RequireApproval { .. }
        ));
        // A different scope falls to the broader tier, whose deny applies.
        assert!(matches!(
            evaluate_acl(&rules, "proj", "THR-2", "drop_table"),
            AclDecision::Deny { .. }
        ));
        let same_tier = vec![
            json!({
                "conn_id": "MCPC-1", "project_id": "proj", "scope_id": "THR-1",
                "allow_tools": ["*"], "deny_tools": ["drop_table"], "require_approval_tools": []
            }),
        ];
        let decision = evaluate_acl(&same_tier, "proj", "THR-1", "drop_table");
        assert!(matches!(&decision, AclDecision::Deny { reason } if reason.contains("denied")));

        // 5. Destructive one-way patterns demote wildcard allows to approval.
        for tool in [
            "delete_branch",
            "drop_database",
            "deploy_production",
            "merge_main",
            "force_push",
            "force_push_everything",
            "DESTROY_CLUSTER",
        ] {
            let decision = evaluate_acl(&[global_allow.clone()], "proj", "THR-1", tool);
            assert!(
                matches!(&decision, AclDecision::RequireApproval { reason } if reason.contains("destructive")),
                "{tool} -> {decision:?}"
            );
        }

        // 6. require_approval_tools gates even non-destructive tools.
        let rules = vec![json!({
            "conn_id": "MCPC-1", "project_id": "proj", "scope_id": "*",
            "allow_tools": ["*"], "deny_tools": [],
            "require_approval_tools": ["send_email"]
        })];
        let decision = evaluate_acl(&rules, "proj", "THR-1", "send_email");
        assert!(
            matches!(&decision, AclDecision::RequireApproval { reason } if reason.contains("require_approval_tools")),
            "{decision:?}"
        );

        // 7. Explicit pre-approval by exact tool name overrides the
        //    destructive pattern demotion (but never deny/require lists).
        let rules = vec![json!({
            "conn_id": "MCPC-1", "project_id": "proj", "scope_id": "*",
            "allow_tools": ["deploy_prod"], "deny_tools": [], "require_approval_tools": []
        })];
        assert_eq!(
            evaluate_acl(&rules, "proj", "THR-1", "deploy_prod"),
            AclDecision::Allow
        );
        // Other tools still default-deny under this narrow rule.
        assert!(matches!(
            evaluate_acl(&rules, "proj", "THR-1", "deploy_other"),
            AclDecision::Deny { .. }
        ));

        // 8. Prefix wildcard entries in tool lists work both ways.
        let rules = vec![json!({
            "conn_id": "MCPC-1", "project_id": "proj", "scope_id": "*",
            "allow_tools": ["read_*"], "deny_tools": ["read_secret*"], "require_approval_tools": []
        })];
        assert_eq!(
            evaluate_acl(&rules, "proj", "THR-1", "read_data"),
            AclDecision::Allow
        );
        assert!(matches!(
            evaluate_acl(&rules, "proj", "THR-1", "read_secret_key"),
            AclDecision::Deny { .. }
        ));
    }

    #[test]
    fn parse_mcp_response_supports_json_and_streamable_sse() {
        let plain = r#"{"jsonrpc":"2.0","id":1,"result":{"ok":true}}"#;
        let v = parse_mcp_response_body("application/json", plain).unwrap();
        assert_eq!(v["result"]["ok"], true);

        let sse = "event: message\ndata: {\"jsonrpc\":\"2.0\",\"method\":\"notifications/progress\",\"params\":{}}\n\nevent: message\ndata: {\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{\"content\":[{\"type\":\"text\",\"text\":\"hello\"}]}}\n\n";
        let v2 = parse_mcp_response_body("text/event-stream; charset=utf-8", sse).unwrap();
        assert_eq!(v2["id"], 2);
        assert_eq!(v2["result"]["content"][0]["text"], "hello");

        // Multi-line SSE data payload.
        let multi = "event: message\ndata: {\"jsonrpc\":\"2.0\",\ndata: \"id\":3,\"result\":{\"ok\":1}}\n\n";
        let v3 = parse_mcp_response_body("text/event-stream", multi).unwrap();
        assert_eq!(v3["result"]["ok"], 1);

        assert!(parse_mcp_response_body("application/json", "").is_err());
        assert!(parse_mcp_response_body("text/event-stream", "event: ping\n\n").is_err());
    }

    #[test]
    fn forward_upstream_sends_streamable_accept_and_handles_sse_and_session() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            for idx in 0..3 {
                let (mut stream, _) = listener.accept().unwrap();
                let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                let mut raw = Vec::new();
                let mut chunk = [0u8; 4096];
                let mut header_end: Option<usize> = None;
                let mut content_len: usize = 0;
                loop {
                    let n = stream.read(&mut chunk).unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    raw.extend_from_slice(&chunk[..n]);
                    if header_end.is_none() {
                        if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                            let end = pos + 4;
                            header_end = Some(end);
                            let hdr_str = String::from_utf8_lossy(&raw[..end]);
                            for line in hdr_str.lines() {
                                if let Some((k, v)) = line.split_once(':') {
                                    if k.trim().eq_ignore_ascii_case("content-length") {
                                        content_len = v.trim().parse().unwrap_or(0);
                                    }
                                }
                            }
                        }
                    }
                    if let Some(end) = header_end {
                        if raw.len() >= end + content_len {
                            break;
                        }
                    }
                }
                let req = String::from_utf8_lossy(&raw).to_string();
                let lower = req.to_ascii_lowercase();
                assert!(
                    lower.contains("accept: application/json, text/event-stream"),
                    "missing Streamable HTTP Accept header: {req}"
                );
                assert!(
                    lower.contains("authorization: bearer tok-test-123"),
                    "missing bearer auth: {req}"
                );
                let (status_line, extra_hdr, ct, body) = match idx {
                    // Request 0: simulate stateful server demanding Mcp-Session-Id.
                    0 => (
                        "HTTP/1.1 400 Bad Request",
                        "",
                        "application/json",
                        r#"{"error":"Missing Mcp-Session-Id; initialize first"}"#,
                    ),
                    // Request 1: initialize handshake returns session header + SSE body.
                    1 => {
                        assert!(req.contains("\"method\":\"initialize\""), "{req}");
                        (
                            "HTTP/1.1 200 OK",
                            "Mcp-Session-Id: sess-abc-99\r\n",
                            "text/event-stream",
                            "event: message\ndata: {\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"protocolVersion\":\"2025-03-26\"}}\n\n",
                        )
                    }
                    // Request 2: retried tools/call includes Mcp-Session-Id and gets SSE result.
                    _ => {
                        assert!(lower.contains("mcp-session-id: sess-abc-99"), "{req}");
                        (
                            "HTTP/1.1 200 OK",
                            "",
                            "text/event-stream",
                            "event: message\ndata: {\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{\"login\":\"insightflo\"}}\n\n",
                        )
                    }
                };
                let resp = format!(
                    "{status_line}\r\n{extra_hdr}Content-Type: {ct}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
            }
        });

        let out = forward_upstream_tool_call(
            &format!("http://{addr}/mcp"),
            "get_me",
            &json!({}),
            Some("tok-test-123"),
        )
        .expect("streamable HTTP + session fallback should succeed");
        assert_eq!(out["status"], "forwarded");
        assert_eq!(out["http_status"], 200);
        assert_eq!(out["response"]["result"]["login"], "insightflo");
        server.join().unwrap();
    }
}
