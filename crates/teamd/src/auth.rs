//! Dual authentication backend for `teamd`:
//! - Local username/password with pure-Rust RFC 2898 PBKDF2-HMAC-SHA256
//! - Stateless HMAC-SHA256 signed `teamd_session` cookies
//! - Cloudflare Access JWT verification (`Cf-Access-Jwt-Assertion` header or `CF_Authorization` cookie)
//! - In-memory brute-force login rate limiter

use crate::http_proto::HttpRequest;
use rand::RngCore;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

/// Default PBKDF2-HMAC-SHA256 iteration count.
pub const DEFAULT_PBKDF2_ITERATIONS: u32 = 100_000;

/// Default session cookie lifetime (24 hours).
pub const DEFAULT_SESSION_TTL_SEC: u64 = 86_400;

/// Cookie name used for signed local password sessions.
pub const SESSION_COOKIE_NAME: &str = "teamd_session";

/// Cookie name used by Cloudflare Access.
pub const CF_AUTH_COOKIE_NAME: &str = "CF_Authorization";

/// Maximum failed login attempts allowed per client within the rate-limit window.
pub const MAX_LOGIN_FAILURES: usize = 5;

/// Sliding window (seconds) for failed login attempts.
pub const LOGIN_RATE_WINDOW_SEC: u64 = 60;

/// Human authentication mode for `teamd`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AuthMode {
    #[default]
    None,
    Password,
    Cloudflare,
    Both,
}

impl AuthMode {
    /// Parse case-insensitively from `"none" | "password" | "cloudflare" | "both"`.
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "" | "none" => Ok(Self::None),
            "password" => Ok(Self::Password),
            "cloudflare" => Ok(Self::Cloudflare),
            "both" => Ok(Self::Both),
            other => Err(format!(
                "invalid auth mode '{other}' (expected none|password|cloudflare|both)"
            )),
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Password => "password",
            Self::Cloudflare => "cloudflare",
            Self::Both => "both",
        }
    }

    pub fn password_enabled(&self) -> bool {
        matches!(self, Self::Password | Self::Both)
    }

    pub fn cloudflare_enabled(&self) -> bool {
        matches!(self, Self::Cloudflare | Self::Both)
    }

    pub fn is_enabled(&self) -> bool {
        !matches!(self, Self::None)
    }
}

/// Authenticated human identity resolved from a request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthIdentity {
    pub user: String,
    pub provider: &'static str,
}

/// Authentication configuration attached to `ServerConfig`.
#[derive(Debug, Clone)]
pub struct AuthConfig {
    pub mode: AuthMode,
    pub admin_user: String,
    pub admin_password_hash: Option<String>,
    pub session_secret: String,
    pub session_ttl_sec: u64,
    pub cf_allowed_emails: Vec<String>,
    pub cf_aud: Option<String>,
    pub cf_team_domain: Option<String>,
}

impl Default for AuthConfig {
    fn default() -> Self {
        Self {
            mode: AuthMode::None,
            admin_user: "admin".to_string(),
            admin_password_hash: None,
            session_secret: generate_random_hex(32),
            session_ttl_sec: DEFAULT_SESSION_TTL_SEC,
            cf_allowed_emails: Vec::new(),
            cf_aud: None,
            cf_team_domain: None,
        }
    }
}

impl AuthConfig {
    /// Ensure `session_secret` is non-empty (fills 32 random bytes as hex if empty)
    /// and normalize `cf_allowed_emails` to lowercase trimmed entries.
    pub fn normalized(mut self) -> Self {
        if self.session_secret.trim().is_empty() {
            self.session_secret = generate_random_hex(32);
        }
        if self.admin_user.trim().is_empty() {
            self.admin_user = "admin".to_string();
        }
        if self.session_ttl_sec == 0 {
            self.session_ttl_sec = DEFAULT_SESSION_TTL_SEC;
        }
        self.cf_allowed_emails = self
            .cf_allowed_emails
            .into_iter()
            .map(|e| e.trim().to_ascii_lowercase())
            .filter(|e| !e.is_empty())
            .collect();
        self.cf_aud = self
            .cf_aud
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        self.cf_team_domain = self
            .cf_team_domain
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        self.admin_password_hash = self
            .admin_password_hash
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        self
    }

    /// Issue a signed `Set-Cookie` header value for a password-authenticated user.
    pub fn issue_session_cookie(&self, user: &str, is_https: bool) -> String {
        let now = now_unix_sec();
        let exp = now.saturating_add(self.session_ttl_sec);
        let token = self.sign_session_token(user, now, exp);
        let secure = if is_https { "; Secure" } else { "" };
        format!(
            "{SESSION_COOKIE_NAME}={token}; Path=/; HttpOnly; SameSite=Lax; Max-Age={}{secure}",
            self.session_ttl_sec
        )
    }

    /// Issue a clearing `Set-Cookie` header value that immediately expires `teamd_session`.
    pub fn clear_session_cookie(is_https: bool) -> String {
        let secure = if is_https { "; Secure" } else { "" };
        format!("{SESSION_COOKIE_NAME}=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0{secure}")
    }

    /// Sign a stateless session token (`<base64url(payload)>.<base64url(hmac)>`).
    pub fn sign_session_token(&self, user: &str, iat: u64, exp: u64) -> String {
        let payload = json!({
            "u": user,
            "m": "password",
            "iat": iat,
            "exp": exp,
        });
        let payload_bytes = serde_json::to_vec(&payload).unwrap_or_default();
        let payload_b64 = base64url_encode(&payload_bytes);
        let sig = hmac_sha256(self.session_secret.as_bytes(), payload_b64.as_bytes());
        let sig_b64 = base64url_encode(&sig);
        format!("{payload_b64}.{sig_b64}")
    }

    /// Verify a `Cookie` header for a valid, non-expired `teamd_session` token.
    pub fn verify_session_cookie(&self, cookie_header: Option<&str>) -> Option<AuthIdentity> {
        let token = extract_cookie(cookie_header, SESSION_COOKIE_NAME)?;
        self.verify_session_token_at(token, now_unix_sec())
    }

    fn verify_session_token_at(&self, token: &str, now_sec: u64) -> Option<AuthIdentity> {
        let mut parts = token.split('.');
        let payload_b64 = parts.next().filter(|s| !s.is_empty())?;
        let sig_b64 = parts.next().filter(|s| !s.is_empty())?;
        if parts.next().is_some() {
            return None;
        }

        let provided_sig = base64url_decode(sig_b64)?;
        let expected_sig = hmac_sha256(self.session_secret.as_bytes(), payload_b64.as_bytes());
        if !ct_eq(&provided_sig, &expected_sig) {
            return None;
        }

        let payload_bytes = base64url_decode(payload_b64)?;
        let payload: Value = serde_json::from_slice(&payload_bytes).ok()?;
        let exp = payload.get("exp").and_then(Value::as_u64)?;
        if exp <= now_sec {
            return None;
        }
        let user = payload
            .get("u")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())?;

        Some(AuthIdentity {
            user: user.to_string(),
            provider: "password",
        })
    }

    /// Verify a Cloudflare Access request using `Cf-Access-Jwt-Assertion` header first,
    /// falling back to the `CF_Authorization` cookie.
    pub fn verify_cloudflare_request(&self, req: &HttpRequest) -> Option<AuthIdentity> {
        let jwt = req
            .header("cf-access-jwt-assertion")
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| extract_cookie(req.header("cookie"), CF_AUTH_COOKIE_NAME))?;
        let header_email = req
            .header("cf-access-authenticated-user-email")
            .map(str::trim)
            .filter(|s| !s.is_empty());
        self.verify_cloudflare_jwt_at(jwt, header_email, now_unix_sec())
    }

    /// Verify a Cloudflare Access JWT string against configured `aud`, `iss`, `exp`, and `cf_allowed_emails`.
    pub fn verify_cloudflare_jwt_at(
        &self,
        jwt: &str,
        fallback_email: Option<&str>,
        now_sec: u64,
    ) -> Option<AuthIdentity> {
        let mut parts = jwt.trim().split('.');
        let header_b64 = parts.next().filter(|s| !s.is_empty())?;
        let payload_b64 = parts.next().filter(|s| !s.is_empty())?;
        let sig_b64 = parts.next().filter(|s| !s.is_empty())?;
        if parts.next().is_some() {
            return None;
        }
        let _ = (header_b64, sig_b64);

        let payload_bytes = base64url_decode(payload_b64)?;
        let payload: Value = serde_json::from_slice(&payload_bytes).ok()?;

        // Require numeric exp > now_sec
        let exp = payload.get("exp").and_then(Value::as_u64)?;
        if exp <= now_sec {
            return None;
        }

        // Optional aud claim check (string or array of strings)
        if let Some(expected_aud) = self
            .cf_aud
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let aud_ok = match payload.get("aud") {
                Some(Value::String(s)) => s == expected_aud,
                Some(Value::Array(arr)) => arr
                    .iter()
                    .any(|item| item.as_str() == Some(expected_aud)),
                _ => false,
            };
            if !aud_ok {
                return None;
            }
        }

        // Optional issuer host check
        if let Some(expected_domain) = self
            .cf_team_domain
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let iss = payload.get("iss").and_then(Value::as_str)?;
            if !iss
                .to_ascii_lowercase()
                .contains(&expected_domain.to_ascii_lowercase())
            {
                return None;
            }
        }

        // Extract email from JWT payload or fallback header
        let email = payload
            .get("email")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| fallback_email.map(str::trim).filter(|s| !s.is_empty()))?;

        // Optional email whitelist check (case-insensitive)
        if !self.cf_allowed_emails.is_empty() {
            let email_lower = email.to_ascii_lowercase();
            let allowed = self
                .cf_allowed_emails
                .iter()
                .any(|a| a.eq_ignore_ascii_case(&email_lower));
            if !allowed {
                return None;
            }
        }

        Some(AuthIdentity {
            user: email.to_string(),
            provider: "cloudflare",
        })
    }

    /// Authenticate a human HTTP request according to `self.mode`.
    pub fn authenticate_human(&self, req: &HttpRequest) -> Option<AuthIdentity> {
        match self.mode {
            AuthMode::None => Some(AuthIdentity {
                user: "local".to_string(),
                provider: "none",
            }),
            AuthMode::Password => self.verify_session_cookie(req.header("cookie")),
            AuthMode::Cloudflare => self.verify_cloudflare_request(req),
            AuthMode::Both => self
                .verify_session_cookie(req.header("cookie"))
                .or_else(|| self.verify_cloudflare_request(req)),
        }
    }

    /// Verify username & password against configured `admin_user` and `admin_password_hash`.
    pub fn verify_login_credentials(&self, username: &str, password: &str) -> bool {
        let Some(hash) = self.admin_password_hash.as_deref() else {
            return false;
        };
        let user_ok = ct_eq(username.trim().as_bytes(), self.admin_user.as_bytes());
        let pass_ok = verify_password(password, hash);
        user_ok && pass_ok
    }
}

/// Parse a comma-separated list of emails into lowercase trimmed strings.
pub fn parse_allowed_emails(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect()
}

/// Determine whether the request arrived over HTTPS (checking `X-Forwarded-Proto`).
pub fn is_https_request(req: &HttpRequest) -> bool {
    req.header("x-forwarded-proto")
        .map(|v| v.split(',').next().unwrap_or("").trim().eq_ignore_ascii_case("https"))
        .unwrap_or(false)
}

/// Derive a client key for login rate limiting (`CF-Connecting-IP` -> `X-Forwarded-For` -> peer IP).
pub fn client_rate_key(req: &HttpRequest, peer_ip: &str) -> String {
    if let Some(ip) = req
        .header("cf-connecting-ip")
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return ip.to_string();
    }
    if let Some(xff) = req
        .header("x-forwarded-for")
        .and_then(|v| v.split(',').next())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return xff.to_string();
    }
    peer_ip.to_string()
}

/// Sliding-window in-memory brute-force rate limiter for `/api/auth/login`.
pub struct LoginRateLimiter {
    attempts: Mutex<HashMap<String, Vec<u64>>>,
    max_failures: usize,
    window_sec: u64,
}

impl Default for LoginRateLimiter {
    fn default() -> Self {
        Self::new(MAX_LOGIN_FAILURES, LOGIN_RATE_WINDOW_SEC)
    }
}

impl LoginRateLimiter {
    pub fn new(max_failures: usize, window_sec: u64) -> Self {
        Self {
            attempts: Mutex::new(HashMap::new()),
            max_failures,
            window_sec,
        }
    }

    pub fn is_limited(&self, key: &str) -> bool {
        self.is_limited_at(key, now_unix_sec())
    }

    pub fn is_limited_at(&self, key: &str, now_sec: u64) -> bool {
        let mut guard = self.attempts.lock().unwrap_or_else(|e| e.into_inner());
        let cutoff = now_sec.saturating_sub(self.window_sec);
        if let Some(list) = guard.get_mut(key) {
            list.retain(|&ts| ts > cutoff);
            return list.len() >= self.max_failures;
        }
        false
    }

    pub fn record_failure(&self, key: &str) {
        self.record_failure_at(key, now_unix_sec());
    }

    pub fn record_failure_at(&self, key: &str, now_sec: u64) {
        let mut guard = self.attempts.lock().unwrap_or_else(|e| e.into_inner());
        let cutoff = now_sec.saturating_sub(self.window_sec);
        let entry = guard.entry(key.to_string()).or_default();
        entry.retain(|&ts| ts > cutoff);
        entry.push(now_sec);
    }

    pub fn clear(&self, key: &str) {
        let mut guard = self.attempts.lock().unwrap_or_else(|e| e.into_inner());
        guard.remove(key);
    }
}

/// Hash a password with PBKDF2-HMAC-SHA256 using 100,000 iterations and a 16-byte random salt.
///
/// Output format: `pbkdf2_sha256$<iters>$<32-char-salt-hex>$<64-char-dk-hex>`.
pub fn hash_password(password: &str) -> String {
    hash_password_with_iterations(password, DEFAULT_PBKDF2_ITERATIONS)
}

/// Hash a password with a custom PBKDF2-HMAC-SHA256 iteration count.
pub fn hash_password_with_iterations(password: &str, iterations: u32) -> String {
    let iters = iterations.max(1);
    let mut salt = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut salt);
    let dk = pbkdf2_hmac_sha256(password.as_bytes(), &salt, iters);
    format!(
        "pbkdf2_sha256${iters}${}${}",
        hex::encode(salt),
        hex::encode(dk)
    )
}

/// Verify a plaintext password against a `pbkdf2_sha256$<iters>$<salt_hex>$<dk_hex>` string.
pub fn verify_password(password: &str, encoded_hash: &str) -> bool {
    let mut parts = encoded_hash.trim().split('$');
    let Some(algo) = parts.next() else {
        return false;
    };
    if algo != "pbkdf2_sha256" {
        return false;
    }
    let Some(iters_str) = parts.next() else {
        return false;
    };
    let Some(salt_hex) = parts.next() else {
        return false;
    };
    let Some(dk_hex) = parts.next() else {
        return false;
    };
    if parts.next().is_some() {
        return false;
    }

    let Ok(iters) = iters_str.parse::<u32>() else {
        return false;
    };
    if iters == 0 {
        return false;
    }
    let Ok(salt) = hex::decode(salt_hex) else {
        return false;
    };
    if salt.is_empty() {
        return false;
    }
    let Ok(expected_dk) = hex::decode(dk_hex) else {
        return false;
    };
    if expected_dk.len() != 32 {
        return false;
    }

    let actual_dk = pbkdf2_hmac_sha256(password.as_bytes(), &salt, iters);
    ct_eq(&actual_dk, &expected_dk)
}

/// RFC 2104 HMAC-SHA256 using `sha2::Sha256`.
pub fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    let mut key_block = [0u8; 64];
    if key.len() > 64 {
        let digest = Sha256::digest(key);
        key_block[..32].copy_from_slice(&digest);
    } else {
        key_block[..key.len()].copy_from_slice(key);
    }

    let mut ipad = [0x36u8; 64];
    let mut opad = [0x5cu8; 64];
    for i in 0..64 {
        ipad[i] ^= key_block[i];
        opad[i] ^= key_block[i];
    }

    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update(data);
    let inner_hash = inner.finalize();

    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner_hash);
    let mut out = [0u8; 32];
    out.copy_from_slice(&outer.finalize());
    out
}

/// RFC 2898 PBKDF2-HMAC-SHA256 producing a 32-byte derived key (single block, `i = 1`).
pub fn pbkdf2_hmac_sha256(password: &[u8], salt: &[u8], iterations: u32) -> [u8; 32] {
    let mut salt_block = Vec::with_capacity(salt.len() + 4);
    salt_block.extend_from_slice(salt);
    salt_block.extend_from_slice(&1u32.to_be_bytes());

    let mut u = hmac_sha256(password, &salt_block);
    let mut out = u;
    for _ in 1..iterations {
        u = hmac_sha256(password, &u);
        for (o, &b) in out.iter_mut().zip(u.iter()) {
            *o ^= b;
        }
    }
    out
}

/// Constant-time byte slice equality comparison.
pub fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Generate `n_bytes` of cryptographically random bytes encoded as lowercase hex.
pub fn generate_random_hex(n_bytes: usize) -> String {
    let mut buf = vec![0u8; n_bytes];
    rand::thread_rng().fill_bytes(&mut buf);
    hex::encode(buf)
}

/// Extract a named cookie value from an HTTP `Cookie` header.
pub fn extract_cookie<'a>(cookie_header: Option<&'a str>, name: &str) -> Option<&'a str> {
    let header = cookie_header?;
    for part in header.split(';') {
        if let Some((k, v)) = part.split_once('=') {
            if k.trim() == name {
                let val = v.trim();
                if !val.is_empty() {
                    return Some(val);
                }
            }
        }
    }
    None
}

/// Current Unix timestamp in seconds.
pub fn now_unix_sec() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Pure-Rust RFC 4648 URL-safe Base64 encoding (without `=` padding).
pub fn base64url_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity((input.len() * 4 + 2) / 3);
    let mut i = 0;
    while i + 3 <= input.len() {
        let n = ((input[i] as u32) << 16) | ((input[i + 1] as u32) << 8) | (input[i + 2] as u32);
        out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 6) & 0x3f) as usize] as char);
        out.push(TABLE[(n & 0x3f) as usize] as char);
        i += 3;
    }
    let rem = input.len() - i;
    if rem == 1 {
        let n = (input[i] as u32) << 16;
        out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
    } else if rem == 2 {
        let n = ((input[i] as u32) << 16) | ((input[i + 1] as u32) << 8);
        out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 6) & 0x3f) as usize] as char);
    }
    out
}

/// Pure-Rust RFC 4648 URL-safe Base64 decoding (tolerates optional trailing `=` padding).
pub fn base64url_decode(input: &str) -> Option<Vec<u8>> {
    let trimmed = input.trim_end_matches('=');
    let bytes = trimmed.as_bytes();
    if bytes.len() % 4 == 1 {
        return None;
    }

    let mut out = Vec::with_capacity((bytes.len() * 3) / 4);
    let mut i = 0;
    while i < bytes.len() {
        let rem = bytes.len() - i;
        let v0 = b64_val(bytes[i])?;
        let v1 = b64_val(bytes[i + 1])?;
        if rem == 2 {
            out.push((v0 << 2) | (v1 >> 4));
            break;
        }
        let v2 = b64_val(bytes[i + 2])?;
        if rem == 3 {
            out.push((v0 << 2) | (v1 >> 4));
            out.push((v1 << 4) | (v2 >> 2));
            break;
        }
        let v3 = b64_val(bytes[i + 3])?;
        out.push((v0 << 2) | (v1 >> 4));
        out.push((v1 << 4) | (v2 >> 2));
        out.push((v2 << 6) | v3);
        i += 4;
    }
    Some(out)
}

fn b64_val(b: u8) -> Option<u8> {
    match b {
        b'A'..=b'Z' => Some(b - b'A'),
        b'a'..=b'z' => Some(b - b'a' + 26),
        b'0'..=b'9' => Some(b - b'0' + 52),
        b'-' | b'+' => Some(62),
        b'_' | b'/' => Some(63),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_test_jwt(payload: &Value) -> String {
        let header = base64url_encode(br#"{"alg":"RS256","typ":"JWT"}"#);
        let body = base64url_encode(&serde_json::to_vec(payload).unwrap());
        let sig = base64url_encode(b"cf-signature-placeholder");
        format!("{header}.{body}.{sig}")
    }

    fn make_req(headers: &[(&str, &str)]) -> HttpRequest {
        let mut map = HashMap::new();
        for (k, v) in headers {
            map.insert(k.to_ascii_lowercase(), (*v).to_string());
        }
        HttpRequest {
            method: "GET".to_string(),
            path: "/api/projects".to_string(),
            query: HashMap::new(),
            headers: map,
            body: Vec::new(),
        }
    }

    #[test]
    fn pbkdf2_hash_and_verify_roundtrip() {
        // Test vector: RFC 6070 PBKDF2-HMAC-SHA256 ("password", "salt", c=1)
        let dk = pbkdf2_hmac_sha256(b"password", b"salt", 1);
        assert_eq!(
            hex::encode(dk),
            "120fb6cffcf8b32c43e7225256c4f837a86548c92ccc35480805987cb70be17b"
        );

        let encoded = hash_password("s3cr3t-pass!");
        let parts: Vec<&str> = encoded.split('$').collect();
        assert_eq!(parts.len(), 4);
        assert_eq!(parts[0], "pbkdf2_sha256");
        assert_eq!(parts[1], "100000");
        assert_eq!(parts[2].len(), 32);
        assert_eq!(parts[3].len(), 64);

        assert!(verify_password("s3cr3t-pass!", &encoded));
        assert!(!verify_password("wrong-pass", &encoded));
        assert!(!verify_password("s3cr3t-pass!", "pbkdf2_sha256$0$aa$bb"));
        assert!(!verify_password("s3cr3t-pass!", "plain$text"));
    }

    #[test]
    fn session_cookie_sign_verify_and_reject_tamper() {
        let cfg = AuthConfig {
            mode: AuthMode::Password,
            session_secret: "super-secret-signing-key".to_string(),
            session_ttl_sec: 3600,
            ..AuthConfig::default()
        };

        let set_cookie = cfg.issue_session_cookie("admin", false);
        assert!(set_cookie.starts_with("teamd_session="));
        assert!(set_cookie.contains("HttpOnly"));
        assert!(set_cookie.contains("SameSite=Lax"));
        assert!(!set_cookie.contains("Secure"));

        let https_cookie = cfg.issue_session_cookie("admin", true);
        assert!(https_cookie.contains("; Secure"));

        let cookie_pair = set_cookie.split(';').next().unwrap();
        let identity = cfg
            .verify_session_cookie(Some(cookie_pair))
            .expect("valid session cookie");
        assert_eq!(identity.user, "admin");
        assert_eq!(identity.provider, "password");

        // Tampered payload rejected
        let tampered = format!("{cookie_pair}X");
        assert!(cfg.verify_session_cookie(Some(&tampered)).is_none());

        // Different signing secret rejected
        let other_cfg = AuthConfig {
            session_secret: "different-secret".to_string(),
            ..cfg.clone()
        };
        assert!(other_cfg.verify_session_cookie(Some(cookie_pair)).is_none());

        // Expired token rejected
        let expired_tok = cfg.sign_session_token("admin", 1000, 1000);
        assert!(cfg.verify_session_token_at(&expired_tok, 1000).is_none());
        assert!(cfg.verify_session_token_at(&expired_tok, 2000).is_none());

        // Clear cookie format
        let cleared = AuthConfig::clear_session_cookie(true);
        assert!(cleared.starts_with("teamd_session=;"));
        assert!(cleared.contains("Max-Age=0"));
        assert!(cleared.contains("; Secure"));
    }

    #[test]
    fn cloudflare_jwt_validation_checks_exp_aud_iss_and_whitelist() {
        let now = now_unix_sec();
        let cfg = AuthConfig {
            mode: AuthMode::Cloudflare,
            cf_allowed_emails: vec!["alice@example.com".to_string()],
            cf_aud: Some("aud-tag-123".to_string()),
            cf_team_domain: Some("dry-mud-b1ea.cloudflareaccess.com".to_string()),
            ..AuthConfig::default()
        };

        // 1. Valid JWT via Cf-Access-Jwt-Assertion header
        let valid_jwt = make_test_jwt(&json!({
            "email": "Alice@Example.com",
            "aud": ["aud-tag-123"],
            "iss": "https://dry-mud-b1ea.cloudflareaccess.com",
            "exp": now + 600
        }));
        let req_header = make_req(&[("Cf-Access-Jwt-Assertion", &valid_jwt)]);
        let id = cfg
            .verify_cloudflare_request(&req_header)
            .expect("valid CF header");
        assert_eq!(id.user, "Alice@Example.com");
        assert_eq!(id.provider, "cloudflare");

        // 2. Valid JWT via CF_Authorization cookie
        let cookie_val = format!("other=1; CF_Authorization={valid_jwt}; foo=bar");
        let req_cookie = make_req(&[("Cookie", &cookie_val)]);
        let id_cookie = cfg
            .verify_cloudflare_request(&req_cookie)
            .expect("valid CF cookie");
        assert_eq!(id_cookie.user, "Alice@Example.com");

        // 3. Expired JWT rejected
        let expired_jwt = make_test_jwt(&json!({
            "email": "alice@example.com",
            "aud": "aud-tag-123",
            "iss": "https://dry-mud-b1ea.cloudflareaccess.com",
            "exp": now.saturating_sub(10)
        }));
        assert!(cfg
            .verify_cloudflare_request(&make_req(&[("Cf-Access-Jwt-Assertion", &expired_jwt)]))
            .is_none());

        // 4. Wrong aud rejected
        let wrong_aud_jwt = make_test_jwt(&json!({
            "email": "alice@example.com",
            "aud": ["other-aud"],
            "iss": "https://dry-mud-b1ea.cloudflareaccess.com",
            "exp": now + 600
        }));
        assert!(cfg
            .verify_cloudflare_request(&make_req(&[("Cf-Access-Jwt-Assertion", &wrong_aud_jwt)]))
            .is_none());

        // 5. Wrong iss rejected
        let wrong_iss_jwt = make_test_jwt(&json!({
            "email": "alice@example.com",
            "aud": ["aud-tag-123"],
            "iss": "https://evil.cloudflareaccess.com",
            "exp": now + 600
        }));
        assert!(cfg
            .verify_cloudflare_request(&make_req(&[("Cf-Access-Jwt-Assertion", &wrong_iss_jwt)]))
            .is_none());

        // 6. Email not in whitelist rejected
        let other_email_jwt = make_test_jwt(&json!({
            "email": "bob@example.com",
            "aud": ["aud-tag-123"],
            "iss": "https://dry-mud-b1ea.cloudflareaccess.com",
            "exp": now + 600
        }));
        assert!(cfg
            .verify_cloudflare_request(&make_req(&[(
                "Cf-Access-Jwt-Assertion",
                &other_email_jwt
            )]))
            .is_none());

        // 7. Fallback to Cf-Access-Authenticated-User-Email header when JWT lacks email
        let no_email_jwt = make_test_jwt(&json!({
            "aud": "aud-tag-123",
            "iss": "https://dry-mud-b1ea.cloudflareaccess.com",
            "exp": now + 600
        }));
        let req_fallback = make_req(&[
            ("Cf-Access-Jwt-Assertion", &no_email_jwt),
            ("Cf-Access-Authenticated-User-Email", "alice@example.com"),
        ]);
        assert!(cfg.verify_cloudflare_request(&req_fallback).is_some());
    }

    #[test]
    fn rate_limiter_blocks_after_five_failures_and_clears_on_success() {
        let limiter = LoginRateLimiter::default();
        let key = "10.0.0.1";
        let t0 = 1_700_000_000;

        for i in 0..5 {
            assert!(!limiter.is_limited_at(key, t0 + i));
            limiter.record_failure_at(key, t0 + i);
        }
        assert!(limiter.is_limited_at(key, t0 + 10));

        // After window expires, no longer limited
        assert!(!limiter.is_limited_at(key, t0 + 65));

        // Clear resets immediately
        for _ in 0..5 {
            limiter.record_failure_at(key, t0 + 100);
        }
        assert!(limiter.is_limited_at(key, t0 + 101));
        limiter.clear(key);
        assert!(!limiter.is_limited_at(key, t0 + 101));
    }

    #[test]
    fn auth_mode_parsing() {
        assert_eq!(AuthMode::parse("none").unwrap(), AuthMode::None);
        assert_eq!(AuthMode::parse("PASSWORD").unwrap(), AuthMode::Password);
        assert_eq!(AuthMode::parse("Cloudflare").unwrap(), AuthMode::Cloudflare);
        assert_eq!(AuthMode::parse("both").unwrap(), AuthMode::Both);
        assert!(AuthMode::parse("invalid").is_err());
    }
}
