//! Dual authentication backend for `teamd`:
//! - Local username/password with pure-Rust RFC 2898 PBKDF2-HMAC-SHA256
//! - Stateless HMAC-SHA256 signed `teamd_session` cookies
//! - Cloudflare Access JWT RS256 cryptographic signature verification via JWKS (`ring`)
//!   (`Cf-Access-Jwt-Assertion` header or `CF_Authorization` cookie)
//! - In-memory brute-force login rate limiter

use crate::http_proto::HttpRequest;
use rand::RngCore;
use ring::signature::{RsaPublicKeyComponents, RSA_PKCS1_2048_8192_SHA256};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fmt;
use std::net::IpAddr;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Default PBKDF2-HMAC-SHA256 iteration count.
pub const DEFAULT_PBKDF2_ITERATIONS: u32 = 100_000;

/// Default session cookie lifetime (24 hours).
pub const DEFAULT_SESSION_TTL_SEC: u64 = 86_400;

/// Cookie name used for signed local password sessions.
pub const SESSION_COOKIE_NAME: &str = "teamd_session";

/// Cookie name used exclusively for invited-person `/api/me` web sessions.
pub const ME_SESSION_COOKIE_NAME: &str = "teamd_me_session";

/// Lifetime of `teamd_me_session` cookies in seconds (30 days).
pub const ME_SESSION_MAX_AGE_SEC: u64 = 2_592_000;

/// Build the `Set-Cookie` header value for an invited-person `/api/me` session.
pub fn issue_me_session_cookie(raw_token: &str, is_https: bool) -> String {
    let secure = if is_https { "; Secure" } else { "" };
    format!(
        "{ME_SESSION_COOKIE_NAME}={raw_token}; HttpOnly; SameSite=Lax; Path=/api/me; Max-Age={ME_SESSION_MAX_AGE_SEC}{secure}"
    )
}

/// Build the clearing `Set-Cookie` header value that immediately expires `teamd_me_session`.
pub fn clear_me_session_cookie(is_https: bool) -> String {
    let secure = if is_https { "; Secure" } else { "" };
    format!("{ME_SESSION_COOKIE_NAME}=; HttpOnly; SameSite=Lax; Path=/api/me; Max-Age=0{secure}")
}

/// Cookie name used by Cloudflare Access.
pub const CF_AUTH_COOKIE_NAME: &str = "CF_Authorization";

/// Maximum failed login attempts allowed per client within the rate-limit window.
pub const MAX_LOGIN_FAILURES: usize = 5;

/// Sliding window (seconds) for failed login attempts.
pub const LOGIN_RATE_WINDOW_SEC: u64 = 60;
/// Number of tracked clients at which expired entries are dropped.
const MAX_LOGIN_RATE_KEYS: usize = 4_096;

/// Maximum accepted Cloudflare Access JWT byte length.
pub const MAX_CF_JWT_BYTES: usize = 8192;

/// Clock skew tolerance (seconds) for Cloudflare Access JWT `exp` and `nbf` checks.
pub const CF_JWT_CLOCK_SKEW_SECS: u64 = 60;

/// Cache TTL for fetched Cloudflare Access JWKS keys.
pub const CF_JWKS_TTL: Duration = Duration::from_secs(3600);

/// Cooldown between JWKS refreshes triggered by an unknown `kid` (DoS protection).
pub const CF_UNKNOWN_KID_REFRESH_COOLDOWN: Duration = Duration::from_secs(30);

/// Cooldown between retries when the JWKS cache is empty and the last fetch failed.
pub const CF_FAILED_FETCH_RETRY_COOLDOWN: Duration = Duration::from_secs(5);

/// HTTP timeout for fetching `{issuer}/cdn-cgi/access/certs`.
pub const CF_JWKS_FETCH_TIMEOUT: Duration = Duration::from_secs(5);

/// Custom JWKS JSON fetcher hook (used for deterministic offline tests or custom transports).
pub type CfJwksFetcher = Arc<dyn Fn(&str) -> Result<String, String> + Send + Sync>;

/// Normalize a Cloudflare Access team domain into an SSRF-safe HTTPS issuer URL.
///
/// Examples:
/// - `my-team` -> `https://my-team.cloudflareaccess.com`
/// - `my-team.cloudflareaccess.com` -> `https://my-team.cloudflareaccess.com`
/// - `https://my-team.cloudflareaccess.com/` -> `https://my-team.cloudflareaccess.com`
///
/// Rejects `http://`, paths, query strings, fragments, userinfo (`@`), ports, and invalid/IP hostnames.
pub fn normalize_cf_issuer(raw: &str) -> Result<String, String> {
    let s = raw.trim().trim_end_matches('/');
    if s.is_empty() {
        return Err("cf_team_domain must not be empty".to_string());
    }
    if s.chars().any(|c| {
        !c.is_ascii()
            || c.is_ascii_whitespace()
            || c.is_ascii_control()
            || matches!(c, '@' | '?' | '#' | '\\')
    }) {
        return Err(format!("invalid cf_team_domain \"{raw}\""));
    }
    let lower = s.to_ascii_lowercase();
    if lower.starts_with("http://") {
        return Err("cf_team_domain must use https (not http)".to_string());
    }
    let host = if let Some(rest) = lower.strip_prefix("https://") {
        if rest.contains('/') {
            return Err(format!("cf_team_domain must not include a path: \"{raw}\""));
        }
        rest.to_string()
    } else if lower.contains("://") || lower.contains('/') {
        return Err(format!("invalid cf_team_domain \"{raw}\""));
    } else if lower.contains('.') {
        lower
    } else {
        format!("{lower}.cloudflareaccess.com")
    };
    if !is_valid_cf_hostname(&host) {
        return Err(format!("invalid cf_team_domain host \"{host}\""));
    }
    Ok(format!("https://{host}"))
}

fn is_valid_cf_hostname(host: &str) -> bool {
    if host.is_empty() || host.len() > 253 || !host.contains('.') || host.contains("..") {
        return false;
    }
    let labels_ok = host.split('.').all(|label| {
        !label.is_empty()
            && label.len() <= 63
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    });
    if !labels_ok {
        return false;
    }
    // Reject all-numeric TLDs (e.g. IPv4 literals such as 127.0.0.1 / 169.254.169.254)
    host.rsplit('.')
        .next()
        .is_some_and(|tld| tld.bytes().any(|b| b.is_ascii_alphabetic()))
}

#[derive(Debug, Clone)]
struct RsaJwk {
    n: Vec<u8>,
    e: Vec<u8>,
}

#[derive(Debug, Default)]
struct JwksCache {
    keys: HashMap<String, RsaJwk>,
    fetched_at: Option<Instant>,
    last_attempt: Option<Instant>,
}

/// Caching RS256 JWKS verifier for Cloudflare Access `{issuer}/cdn-cgi/access/certs`.
#[derive(Clone)]
pub struct CfJwksVerifier {
    jwks_url: String,
    cache: Arc<Mutex<JwksCache>>,
    fetcher: CfJwksFetcher,
}

impl fmt::Debug for CfJwksVerifier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CfJwksVerifier")
            .field("jwks_url", &self.jwks_url)
            .finish()
    }
}

impl CfJwksVerifier {
    /// Create a verifier backed by the default `ureq` HTTPS fetcher (5s timeout, no redirects).
    pub fn new(jwks_url: impl Into<String>) -> Self {
        Self::with_fetcher(jwks_url, Arc::new(fetch_cf_jwks_http))
    }

    /// Create a verifier backed by a custom JWKS fetcher (e.g. offline test fixture).
    pub fn with_fetcher(jwks_url: impl Into<String>, fetcher: CfJwksFetcher) -> Self {
        Self {
            jwks_url: jwks_url.into(),
            cache: Arc::new(Mutex::new(JwksCache::default())),
            fetcher,
        }
    }

    pub fn jwks_url(&self) -> &str {
        &self.jwks_url
    }

    /// Eagerly fetch and cache JWKS keys, returning the number of usable RS256 RSA keys loaded.
    pub fn warm_up(&self) -> Result<usize, String> {
        let keys = self.fetch_and_parse_jwks()?;
        let count = keys.len();
        let now = Instant::now();
        if let Ok(mut guard) = self.cache.lock() {
            guard.keys = keys;
            guard.fetched_at = Some(now);
            guard.last_attempt = Some(now);
        }
        Ok(count)
    }

    /// Seed the JWKS cache directly from raw JWKS JSON (useful for tests or static key bundles).
    pub fn preload_jwks_json(&self, raw_json: &str) -> Result<usize, String> {
        let keys = parse_cf_jwks_json(raw_json)?;
        let count = keys.len();
        let now = Instant::now();
        if let Ok(mut guard) = self.cache.lock() {
            guard.keys = keys;
            guard.fetched_at = Some(now);
            guard.last_attempt = Some(now);
        }
        Ok(count)
    }

    /// Verify an RS256 signature over `signing_input` using the cached/fetched JWK matching `kid`.
    pub fn verify_rs256(
        &self,
        kid: &str,
        signing_input: &[u8],
        signature: &[u8],
    ) -> Result<(), String> {
        let key = self.resolve_key(kid)?;
        let public_key = RsaPublicKeyComponents {
            n: key.n.as_slice(),
            e: key.e.as_slice(),
        };
        public_key
            .verify(&RSA_PKCS1_2048_8192_SHA256, signing_input, signature)
            .map_err(|_| "invalid Cloudflare Access JWT RS256 signature".to_string())
    }

    fn resolve_key(&self, kid: &str) -> Result<RsaJwk, String> {
        let now = Instant::now();
        let (cached_key, should_fetch, cache_empty) = {
            let guard = self
                .cache
                .lock()
                .map_err(|_| "JWKS cache lock poisoned".to_string())?;
            let empty = guard.keys.is_empty();
            let fresh = guard
                .fetched_at
                .is_some_and(|t| now.saturating_duration_since(t) < CF_JWKS_TTL);
            if fresh {
                if let Some(k) = guard.keys.get(kid) {
                    return Ok(k.clone());
                }
            }
            let cooldown = if empty {
                CF_FAILED_FETCH_RETRY_COOLDOWN
            } else {
                CF_UNKNOWN_KID_REFRESH_COOLDOWN
            };
            let cooldown_ok = guard
                .last_attempt
                .is_none_or(|t| now.saturating_duration_since(t) >= cooldown);
            let fallback_key = guard.keys.get(kid).cloned();
            let need_refresh = (!fresh || fallback_key.is_none()) && cooldown_ok;
            (fallback_key, need_refresh, empty)
        };

        if should_fetch {
            match self.fetch_and_parse_jwks() {
                Ok(keys) => {
                    let fetched_now = Instant::now();
                    let found = keys.get(kid).cloned();
                    if let Ok(mut guard) = self.cache.lock() {
                        guard.keys = keys;
                        guard.fetched_at = Some(fetched_now);
                        guard.last_attempt = Some(fetched_now);
                    }
                    return found
                        .ok_or_else(|| "unknown Cloudflare Access signing key".to_string());
                }
                Err(err) => {
                    if let Ok(mut guard) = self.cache.lock() {
                        guard.last_attempt = Some(Instant::now());
                    }
                    if cache_empty {
                        return Err(format!("Cloudflare Access JWKS fetch failed: {err}"));
                    }
                    return cached_key
                        .ok_or_else(|| "unknown Cloudflare Access signing key".to_string());
                }
            }
        }

        if let Some(k) = cached_key {
            return Ok(k);
        }
        if cache_empty {
            return Err("Cloudflare Access JWKS not loaded".to_string());
        }
        Err("unknown Cloudflare Access signing key".to_string())
    }

    fn fetch_and_parse_jwks(&self) -> Result<HashMap<String, RsaJwk>, String> {
        let body = (self.fetcher)(&self.jwks_url)?;
        parse_cf_jwks_json(&body)
    }
}

static GLOBAL_CF_JWKS: OnceLock<Mutex<HashMap<String, Arc<CfJwksVerifier>>>> = OnceLock::new();

fn global_cf_jwks_map() -> &'static Mutex<HashMap<String, Arc<CfJwksVerifier>>> {
    GLOBAL_CF_JWKS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn global_cf_jwks_verifier(jwks_url: &str) -> Arc<CfJwksVerifier> {
    let mut guard = global_cf_jwks_map()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    guard
        .entry(jwks_url.to_string())
        .or_insert_with(|| Arc::new(CfJwksVerifier::new(jwks_url)))
        .clone()
}

/// Register a custom [`CfJwksVerifier`] in the process-wide JWKS cache for `team_domain`.
///
/// Returns the normalized `{issuer}/cdn-cgi/access/certs` URL key.
pub fn register_cf_jwks_verifier(
    team_domain: &str,
    verifier: Arc<CfJwksVerifier>,
) -> Result<String, String> {
    let issuer = normalize_cf_issuer(team_domain)?;
    let jwks_url = format!("{issuer}/cdn-cgi/access/certs");
    let mut guard = global_cf_jwks_map()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    guard.insert(jwks_url.clone(), verifier);
    Ok(jwks_url)
}

/// Remove any registered [`CfJwksVerifier`] for `team_domain` from the process-wide cache.
pub fn unregister_cf_jwks_verifier(team_domain: &str) -> Result<(), String> {
    let issuer = normalize_cf_issuer(team_domain)?;
    let jwks_url = format!("{issuer}/cdn-cgi/access/certs");
    let mut guard = global_cf_jwks_map()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    guard.remove(&jwks_url);
    Ok(())
}

fn fetch_cf_jwks_http(url: &str) -> Result<String, String> {
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(CF_JWKS_FETCH_TIMEOUT)
        .timeout_read(CF_JWKS_FETCH_TIMEOUT)
        .timeout(CF_JWKS_FETCH_TIMEOUT)
        .redirects(0)
        .build();
    let http_res = agent
        .get(url)
        .set("Accept", "application/json")
        .call()
        .map_err(|e| format!("GET {url} failed: {e}"))
        .and_then(|resp| {
            resp.into_string()
                .map_err(|e| format!("read {url} body failed: {e}"))
        });
    match http_res {
        Ok(body) => Ok(body),
        Err(http_err) => {
            if let Ok(path) = std::env::var("TEAMD_CF_JWKS_FILE") {
                let trimmed = path.trim();
                if !trimmed.is_empty() {
                    if let Ok(file_body) = std::fs::read_to_string(trimmed) {
                        return Ok(file_body);
                    }
                }
            }
            Err(http_err)
        }
    }
}

fn parse_cf_jwks_json(raw: &str) -> Result<HashMap<String, RsaJwk>, String> {
    let v: Value = serde_json::from_str(raw).map_err(|e| format!("invalid JWKS JSON: {e}"))?;
    let keys = v
        .get("keys")
        .and_then(Value::as_array)
        .ok_or_else(|| "JWKS missing keys array".to_string())?;
    let mut out = HashMap::new();
    for item in keys {
        let kty = item.get("kty").and_then(Value::as_str).unwrap_or("");
        if kty != "RSA" {
            continue;
        }
        if let Some(u) = item.get("use").and_then(Value::as_str) {
            if u != "sig" {
                continue;
            }
        }
        if let Some(alg) = item.get("alg").and_then(Value::as_str) {
            if alg != "RS256" {
                continue;
            }
        }
        let Some(kid) = item
            .get("kid")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let (Some(n_b64), Some(e_b64)) = (
            item.get("n").and_then(Value::as_str),
            item.get("e").and_then(Value::as_str),
        ) else {
            continue;
        };
        let (Some(n), Some(e)) = (base64url_decode(n_b64), base64url_decode(e_b64)) else {
            continue;
        };
        if n.is_empty() || e.is_empty() {
            continue;
        }
        out.insert(kid.to_string(), RsaJwk { n, e });
    }
    if out.is_empty() {
        return Err("JWKS contained no usable RS256 RSA keys".to_string());
    }
    Ok(out)
}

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

    /// Sign a session token (`<base64url(payload)>.<base64url(hmac)>`).
    /// Includes a random `jti` so consecutive logins within the same second are distinct.
    pub fn sign_session_token(&self, user: &str, iat: u64, exp: u64) -> String {
        let payload = json!({
            "u": user,
            "m": "password",
            "iat": iat,
            "exp": exp,
            "jti": generate_random_hex(16),
        });
        let payload_bytes = serde_json::to_vec(&payload).unwrap_or_default();
        let payload_b64 = base64url_encode(&payload_bytes);
        let sig = hmac_sha256(self.session_secret.as_bytes(), payload_b64.as_bytes());
        let sig_b64 = base64url_encode(&sig);
        format!("{payload_b64}.{sig_b64}")
    }

    /// Verify a `Cookie` header for a valid, non-expired `teamd_session` token.
    pub fn verify_session_cookie(&self, cookie_header: Option<&str>) -> Option<AuthIdentity> {
        self.verify_session_cookie_checked(cookie_header, |_| false)
    }

    /// Verify a `Cookie` header for a valid, non-expired, non-revoked `teamd_session` token.
    pub fn verify_session_cookie_checked(
        &self,
        cookie_header: Option<&str>,
        is_revoked: impl FnOnce(&str) -> bool,
    ) -> Option<AuthIdentity> {
        let token = extract_cookie(cookie_header, SESSION_COOKIE_NAME)?;
        let (identity, _) = self.verify_session_token_with_exp_at(token, now_unix_sec())?;
        if is_revoked(token) {
            return None;
        }
        Some(identity)
    }

    /// Return the `exp` timestamp (Unix seconds) if `token` has a valid signature and is unexpired.
    pub fn verified_session_expiry(&self, token: &str) -> Option<u64> {
        self.verify_session_token_with_exp_at(token, now_unix_sec())
            .map(|(_, exp)| exp)
    }

    #[cfg(test)]
    fn verify_session_token_at(&self, token: &str, now_sec: u64) -> Option<AuthIdentity> {
        self.verify_session_token_with_exp_at(token, now_sec)
            .map(|(identity, _)| identity)
    }

    fn verify_session_token_with_exp_at(
        &self,
        token: &str,
        now_sec: u64,
    ) -> Option<(AuthIdentity, u64)> {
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

        Some((
            AuthIdentity {
                user: user.to_string(),
                provider: "password",
            },
            exp,
        ))
    }

    /// Return the normalized Cloudflare Access JWKS URL if `cf_team_domain` is configured.
    pub fn cf_jwks_url(&self) -> Result<Option<String>, String> {
        let Some(raw_domain) = self
            .cf_team_domain
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            return Ok(None);
        };
        let issuer = normalize_cf_issuer(raw_domain)?;
        Ok(Some(format!("{issuer}/cdn-cgi/access/certs")))
    }

    /// Warm up the process-wide Cloudflare Access JWKS cache for `self.cf_team_domain`.
    pub fn warm_up_cf_jwks(&self) -> Result<usize, String> {
        let Some(jwks_url) = self.cf_jwks_url()? else {
            return Ok(0);
        };
        global_cf_jwks_verifier(&jwks_url).warm_up()
    }

    /// Verify a Cloudflare Access request using `Cf-Access-Jwt-Assertion` header first,
    /// falling back to the `CF_Authorization` cookie.
    pub fn verify_cloudflare_request(&self, req: &HttpRequest) -> Option<AuthIdentity> {
        self.verify_cloudflare_request_with_verifier_at(req, now_unix_sec(), None)
    }

    /// Verify a Cloudflare Access HTTP request at an explicit Unix timestamp and optional verifier.
    pub fn verify_cloudflare_request_with_verifier_at(
        &self,
        req: &HttpRequest,
        now_sec: u64,
        verifier: Option<&CfJwksVerifier>,
    ) -> Option<AuthIdentity> {
        let jwt = req
            .header("cf-access-jwt-assertion")
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| extract_cookie(req.header("cookie"), CF_AUTH_COOKIE_NAME))?;
        let header_email = req
            .header("cf-access-authenticated-user-email")
            .map(str::trim)
            .filter(|s| !s.is_empty());
        self.verify_cloudflare_jwt_with_verifier_at(jwt, header_email, now_sec, verifier)
    }

    /// Verify a Cloudflare Access JWT string using RS256 JWKS verification (rejected unless `cf_team_domain`
    /// is configured) plus `exp`, `nbf`, `aud`, `iss`, email mismatch, and `cf_allowed_emails`.
    pub fn verify_cloudflare_jwt_at(
        &self,
        jwt: &str,
        fallback_email: Option<&str>,
        now_sec: u64,
    ) -> Option<AuthIdentity> {
        self.verify_cloudflare_jwt_with_verifier_at(jwt, fallback_email, now_sec, None)
    }

    /// Verify a Cloudflare Access JWT string using a one-shot custom JWKS fetcher (offline tests).
    pub fn verify_cloudflare_jwt_with_jwks_at(
        &self,
        jwt: &str,
        fallback_email: Option<&str>,
        now_sec: u64,
        fetcher: CfJwksFetcher,
    ) -> Option<AuthIdentity> {
        let jwks_url = match self.cf_jwks_url() {
            Ok(Some(url)) => url,
            Ok(None) => "https://custom-jwks.invalid/cdn-cgi/access/certs".to_string(),
            Err(_) => return None,
        };
        let verifier = CfJwksVerifier::with_fetcher(jwks_url, fetcher);
        self.verify_cloudflare_jwt_with_verifier_at(jwt, fallback_email, now_sec, Some(&verifier))
    }

    /// Verify a Cloudflare Access JWT string against an explicit [`CfJwksVerifier`] (or the
    /// process-wide cached verifier when `verifier` is `None` and `cf_team_domain` is set).
    pub fn verify_cloudflare_jwt_with_verifier_at(
        &self,
        jwt: &str,
        fallback_email: Option<&str>,
        now_sec: u64,
        verifier: Option<&CfJwksVerifier>,
    ) -> Option<AuthIdentity> {
        let token = jwt.trim();
        if token.is_empty() || token.len() > MAX_CF_JWT_BYTES {
            return None;
        }

        let mut parts = token.split('.');
        let header_b64 = parts.next().filter(|s| !s.is_empty())?;
        let payload_b64 = parts.next().filter(|s| !s.is_empty())?;
        let sig_b64 = parts.next().filter(|s| !s.is_empty())?;
        if parts.next().is_some() {
            return None;
        }

        let header_bytes = base64url_decode(header_b64)?;
        let header_val: Value = serde_json::from_slice(&header_bytes).ok()?;
        let alg = header_val.get("alg").and_then(Value::as_str).unwrap_or("");

        // Normalize configured cf_team_domain (fail-closed if invalid/unsafe).
        let expected_issuer = if let Some(raw_domain) = self
            .cf_team_domain
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(normalize_cf_issuer(raw_domain).ok()?)
        } else {
            None
        };

        // Enforce RS256 cryptographic signature verification. Without cf_team_domain (or an
        // explicit JWKS verifier) there is no key to check against, so nothing is accepted.
        if expected_issuer.is_some() || verifier.is_some() {
            if alg != "RS256" {
                return None;
            }
            let kid = header_val
                .get("kid")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())?;

            let sig_bytes = base64url_decode(sig_b64)?;
            let signing_input = format!("{header_b64}.{payload_b64}");

            let global_holder;
            let active_verifier: &CfJwksVerifier = match verifier {
                Some(v) => v,
                None => {
                    let issuer = expected_issuer.as_deref()?;
                    let jwks_url = format!("{issuer}/cdn-cgi/access/certs");
                    global_holder = global_cf_jwks_verifier(&jwks_url);
                    global_holder.as_ref()
                }
            };

            active_verifier
                .verify_rs256(kid, signing_input.as_bytes(), &sig_bytes)
                .ok()?;
        } else {
            return None;
        }

        let payload_bytes = base64url_decode(payload_b64)?;
        let payload: Value = serde_json::from_slice(&payload_bytes).ok()?;

        // Require numeric exp with 60s clock skew tolerance.
        let exp = payload.get("exp").and_then(Value::as_u64)?;
        if now_sec > exp.saturating_add(CF_JWT_CLOCK_SKEW_SECS) {
            return None;
        }

        // Optional nbf claim check with 60s clock skew tolerance.
        if let Some(nbf_val) = payload.get("nbf").filter(|v| !v.is_null()) {
            let nbf = nbf_val.as_i64()?;
            let max_allowed = i64::try_from(now_sec)
                .ok()?
                .saturating_add(CF_JWT_CLOCK_SKEW_SECS as i64);
            if nbf > max_allowed {
                return None;
            }
        }

        // Optional aud claim check (string or array of strings).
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

        // Exact normalized issuer match against normalize_cf_issuer(cf_team_domain).
        if let Some(expected_iss) = expected_issuer.as_deref() {
            let iss_raw = payload.get("iss").and_then(Value::as_str)?.trim();
            let iss_norm = iss_raw
                .strip_suffix('/')
                .unwrap_or(iss_raw)
                .to_ascii_lowercase();
            if iss_norm != expected_iss {
                return None;
            }
        }

        // Extract email from JWT payload and optional header; reject mismatch if both exist.
        let jwt_email = payload
            .get("email")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let header_email = fallback_email.map(str::trim).filter(|s| !s.is_empty());

        if let (Some(j), Some(h)) = (jwt_email, header_email) {
            if !j.eq_ignore_ascii_case(h) {
                return None;
            }
        }

        let email = jwt_email.or(header_email)?;

        // Optional email whitelist check (case-insensitive).
        if !self.cf_allowed_emails.is_empty() {
            let allowed = self
                .cf_allowed_emails
                .iter()
                .any(|a| a.eq_ignore_ascii_case(email));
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
        self.authenticate_human_checked(req, |_| false)
    }

    /// Authenticate a human HTTP request, consulting `is_revoked` for password session tokens.
    pub fn authenticate_human_checked(
        &self,
        req: &HttpRequest,
        is_revoked: impl FnOnce(&str) -> bool,
    ) -> Option<AuthIdentity> {
        match self.mode {
            AuthMode::None => Some(AuthIdentity {
                user: "local".to_string(),
                provider: "none",
            }),
            AuthMode::Password => self.verify_session_cookie_checked(req.header("cookie"), is_revoked),
            AuthMode::Cloudflare => self.verify_cloudflare_request(req),
            AuthMode::Both => self
                .verify_session_cookie_checked(req.header("cookie"), is_revoked)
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

/// An IP address or CIDR prefix allowed to supply forwarding headers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrustedProxy {
    addr: IpAddr,
    prefix_len: u8,
}

impl TrustedProxy {
    /// Parse a single IPv4/IPv6 address or CIDR range (e.g. `127.0.0.1` or `10.0.0.0/8`).
    pub fn parse(raw: &str) -> Result<Self, String> {
        let s = raw.trim();
        if s.is_empty() {
            return Err("empty trusted proxy entry".to_string());
        }
        let (addr_str, prefix_str) = match s.split_once('/') {
            Some((a, p)) => (a.trim(), Some(p.trim())),
            None => (s, None),
        };
        let addr = addr_str
            .parse::<IpAddr>()
            .map_err(|_| format!("invalid trusted proxy address: {raw}"))?
            .to_canonical();
        let max_bits = match addr {
            IpAddr::V4(_) => 32u8,
            IpAddr::V6(_) => 128u8,
        };
        let prefix_len = match prefix_str {
            Some(p) => {
                let bits = p
                    .parse::<u8>()
                    .map_err(|_| format!("invalid trusted proxy prefix: {raw}"))?;
                if bits > max_bits {
                    return Err(format!("trusted proxy prefix out of range: {raw}"));
                }
                bits
            }
            None => max_bits,
        };
        Ok(Self { addr, prefix_len })
    }

    pub fn matches(&self, candidate: IpAddr) -> bool {
        let candidate = candidate.to_canonical();
        match (self.addr, candidate) {
            (IpAddr::V4(net), IpAddr::V4(ip)) => {
                if self.prefix_len == 0 {
                    return true;
                }
                let mask = u32::MAX << (32 - self.prefix_len);
                (u32::from(net) & mask) == (u32::from(ip) & mask)
            }
            (IpAddr::V6(net), IpAddr::V6(ip)) => {
                if self.prefix_len == 0 {
                    return true;
                }
                let mask = u128::MAX << (128 - self.prefix_len);
                (u128::from(net) & mask) == (u128::from(ip) & mask)
            }
            _ => false,
        }
    }
}

/// Parse a comma-separated list of IP addresses or CIDR ranges.
pub fn parse_trusted_proxy_ips(raw: &str) -> Result<Vec<TrustedProxy>, String> {
    raw.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(TrustedProxy::parse)
        .collect()
}

/// Parse a slice of raw IP/CIDR strings into [`TrustedProxy`] entries.
pub fn parse_trusted_proxy_list(entries: &[String]) -> Result<Vec<TrustedProxy>, String> {
    entries
        .iter()
        .map(String::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(TrustedProxy::parse)
        .collect()
}

/// Whether `peer_ip` matches the trusted proxy configuration.
///
/// When `trusted_proxies` is empty, only loopback peers match.
pub fn is_trusted_proxy_peer(peer_ip: &str, trusted_proxies: &[TrustedProxy]) -> bool {
    let Ok(ip) = peer_ip.parse::<IpAddr>() else {
        return false;
    };
    let ip = ip.to_canonical();
    if trusted_proxies.is_empty() {
        ip.is_loopback()
    } else {
        trusted_proxies.iter().any(|entry| entry.matches(ip))
    }
}

/// Derive a client key for rate limiting and unauthenticated per-IP connection limits.
///
/// Forwarding headers are ignored unless `trust_proxy_headers` is enabled AND `peer_ip`
/// matches `trusted_proxies` (loopback only when `trusted_proxies` is empty).
/// Even then only the rightmost valid address of `X-Forwarded-For` is used, because the
/// proxy appends it; earlier entries and `CF-Connecting-IP` may be passed through from
/// the client. Cloudflare Tunnel and Caddy both put the client address in the rightmost
/// position.
pub fn client_rate_key_with_proxies(
    req: &HttpRequest,
    peer_ip: &str,
    trust_proxy_headers: bool,
    trusted_proxies: &[TrustedProxy],
) -> String {
    if !trust_proxy_headers || !is_trusted_proxy_peer(peer_ip, trusted_proxies) {
        return peer_ip.to_string();
    }
    req.header("x-forwarded-for")
        .and_then(|v| v.rsplit(',').next())
        .and_then(|v| v.trim().parse::<IpAddr>().ok())
        .map_or_else(|| peer_ip.to_string(), |ip| ip.to_string())
}

/// Convenience wrapper for [`client_rate_key_with_proxies`] with the default loopback allowlist.
pub fn client_rate_key(req: &HttpRequest, peer_ip: &str, trust_proxy_headers: bool) -> String {
    client_rate_key_with_proxies(req, peer_ip, trust_proxy_headers, &[])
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
        if guard.len() >= MAX_LOGIN_RATE_KEYS {
            guard.retain(|_, list| list.last().is_some_and(|&ts| ts > cutoff));
        }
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

// ---------------------------------------------------------------------------
// RFC 9449 DPoP, RFC 7638 JWK thumbprints, local access token, pairing codes
// ---------------------------------------------------------------------------

/// Maximum accepted DPoP proof byte length.
pub const MAX_DPOP_PROOF_BYTES: usize = 8192;

/// Allowed `iat` skew (seconds) for DPoP proofs.
pub const DPOP_IAT_SKEW_SEC: u64 = 60;

/// Replay-cache retention (seconds) for seen DPoP `jti` values.
pub const DPOP_REPLAY_TTL_SEC: u64 = 120;

/// Maximum number of remembered DPoP `jti` values.
pub const DPOP_REPLAY_MAX_ENTRIES: usize = 4096;

/// Maximum accepted DPoP `jti` length.
pub const DPOP_MAX_JTI_LEN: usize = 128;

/// Prefix of raw credential secrets handed to paired clients (`cred.<hex>`).
pub const CREDENTIAL_PREFIX: &str = "cred.";

/// File name (inside the DB directory) of the loopback local access token.
pub const LOCAL_ACCESS_TOKEN_FILE: &str = "local-access-token";

const CROCKFORD_ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

fn jwk_str<'a>(jwk: &'a Value, key: &str) -> Option<&'a str> {
    jwk.get(key).and_then(Value::as_str)
}

/// Decode a strictly canonical (unpadded, URL-safe) base64url coordinate of `len` bytes.
fn decode_jwk_coord(raw: &str, len: usize) -> Result<Vec<u8>, String> {
    let bytes = base64url_decode(raw).ok_or_else(|| "invalid base64url coordinate".to_string())?;
    if bytes.len() != len || base64url_encode(&bytes) != raw {
        return Err("non-canonical or wrong-length JWK coordinate".to_string());
    }
    Ok(bytes)
}

/// RFC 7638 JWK SHA-256 thumbprint (`base64url`) for `OKP/Ed25519` and `EC/P-256` public keys.
pub fn compute_jwk_thumbprint(jwk: &Value) -> Result<String, String> {
    if !jwk.is_object() {
        return Err("jwk must be a JSON object".to_string());
    }
    if jwk.get("d").is_some() {
        return Err("jwk must not contain private key material".to_string());
    }
    let canonical = match (jwk_str(jwk, "kty"), jwk_str(jwk, "crv")) {
        (Some("OKP"), Some("Ed25519")) => {
            let x = jwk_str(jwk, "x").ok_or_else(|| "jwk missing x".to_string())?;
            decode_jwk_coord(x, 32)?;
            format!(r#"{{"crv":"Ed25519","kty":"OKP","x":"{x}"}}"#)
        }
        (Some("EC"), Some("P-256")) => {
            let x = jwk_str(jwk, "x").ok_or_else(|| "jwk missing x".to_string())?;
            let y = jwk_str(jwk, "y").ok_or_else(|| "jwk missing y".to_string())?;
            decode_jwk_coord(x, 32)?;
            decode_jwk_coord(y, 32)?;
            format!(r#"{{"crv":"P-256","kty":"EC","x":"{x}","y":"{y}"}}"#)
        }
        _ => return Err("unsupported jwk (expected OKP/Ed25519 or EC/P-256)".to_string()),
    };
    Ok(base64url_encode(&Sha256::digest(canonical.as_bytes())))
}

/// Thread-safe replay cache for DPoP `jti` values (120s TTL, bounded size).
pub struct DpopReplayCache {
    seen: Mutex<HashMap<String, u64>>,
    ttl_sec: u64,
    max_entries: usize,
}

impl Default for DpopReplayCache {
    fn default() -> Self {
        Self::new()
    }
}

impl DpopReplayCache {
    pub fn new() -> Self {
        Self::with_limits(DPOP_REPLAY_TTL_SEC, DPOP_REPLAY_MAX_ENTRIES)
    }

    pub fn with_limits(ttl_sec: u64, max_entries: usize) -> Self {
        Self {
            seen: Mutex::new(HashMap::new()),
            ttl_sec,
            max_entries: max_entries.max(1),
        }
    }

    /// Record `key`; returns `false` if it was already seen within the TTL (replay).
    pub fn check_and_insert(&self, key: &str, now_sec: u64) -> bool {
        let mut guard = self.seen.lock().unwrap_or_else(|e| e.into_inner());
        guard.retain(|_, exp| *exp > now_sec);
        if guard.contains_key(key) {
            return false;
        }
        while guard.len() >= self.max_entries {
            let Some(oldest) = guard
                .iter()
                .min_by_key(|(_, exp)| **exp)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            guard.remove(&oldest);
        }
        guard.insert(key.to_string(), now_sec.saturating_add(self.ttl_sec));
        true
    }

    pub fn len(&self) -> usize {
        self.seen.lock().unwrap_or_else(|e| e.into_inner()).len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// Result of a successful DPoP proof verification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedDpop {
    pub jkt: String,
    pub jti: String,
    pub alg: String,
}

/// Normalize an `htu` value: lowercase scheme/host, drop query/fragment and default ports.
pub fn normalize_htu(raw: &str) -> Option<String> {
    let raw = raw.trim();
    let (scheme, rest) = raw.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return None;
    }
    let rest = rest.split('#').next().unwrap_or("");
    let rest = rest.split('?').next().unwrap_or("");
    let (authority, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    if authority.is_empty() || authority.contains('@') {
        return None;
    }
    let mut host = authority.to_ascii_lowercase();
    let default_port = if scheme == "https" { ":443" } else { ":80" };
    if let Some(stripped) = host.strip_suffix(default_port) {
        host = stripped.to_string();
    }
    Some(format!("{scheme}://{host}{path}"))
}

/// `base64url(SHA-256(access_token))` — the DPoP `ath` claim value.
pub fn dpop_ath(access_token: &str) -> String {
    base64url_encode(&Sha256::digest(access_token.as_bytes()))
}

/// Verify an RFC 9449 DPoP proof JWT (`EdDSA` or `ES256`).
pub fn verify_dpop_proof(
    proof_jwt: &str,
    expected_htm: &str,
    expected_htu: &str,
    expected_ath: Option<&str>,
    now_sec: u64,
    replay_cache: &DpopReplayCache,
) -> Result<VerifiedDpop, String> {
    verify_dpop_proof_for_jkt(
        proof_jwt,
        expected_htm,
        expected_htu,
        expected_ath,
        None,
        now_sec,
        replay_cache,
    )
}

/// Like [`verify_dpop_proof`], but when `expected_jkt` is `Some` the proof's key must match it
/// *before* the `jti` is recorded (so foreign keys cannot pollute the replay cache).
pub fn verify_dpop_proof_for_jkt(
    proof_jwt: &str,
    expected_htm: &str,
    expected_htu: &str,
    expected_ath: Option<&str>,
    expected_jkt: Option<&str>,
    now_sec: u64,
    replay_cache: &DpopReplayCache,
) -> Result<VerifiedDpop, String> {
    let proof = proof_jwt.trim();
    if proof.is_empty() || proof.len() > MAX_DPOP_PROOF_BYTES {
        return Err("invalid DPoP proof size".to_string());
    }
    let mut parts = proof.split('.');
    let (Some(h_b64), Some(p_b64), Some(s_b64), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err("DPoP proof must be a 3-part JWS".to_string());
    };
    let header: Value = base64url_decode(h_b64)
        .and_then(|b| serde_json::from_slice(&b).ok())
        .ok_or_else(|| "invalid DPoP header".to_string())?;
    let payload: Value = base64url_decode(p_b64)
        .and_then(|b| serde_json::from_slice(&b).ok())
        .ok_or_else(|| "invalid DPoP payload".to_string())?;
    let sig = base64url_decode(s_b64).ok_or_else(|| "invalid DPoP signature".to_string())?;

    if header.get("typ").and_then(Value::as_str) != Some("dpop+jwt") {
        return Err("DPoP typ must be dpop+jwt".to_string());
    }
    let alg = header
        .get("alg")
        .and_then(Value::as_str)
        .ok_or_else(|| "DPoP alg missing".to_string())?;
    let jwk = header
        .get("jwk")
        .ok_or_else(|| "DPoP jwk missing".to_string())?;
    let jkt = compute_jwk_thumbprint(jwk)?;

    // Public key bytes + signature algorithm, bound to the header `alg`.
    let signing_input = format!("{h_b64}.{p_b64}");
    match alg {
        "EdDSA" => {
            if jwk_str(jwk, "kty") != Some("OKP") || jwk_str(jwk, "crv") != Some("Ed25519") {
                return Err("EdDSA requires an OKP/Ed25519 jwk".to_string());
            }
            let x = decode_jwk_coord(jwk_str(jwk, "x").unwrap_or(""), 32)?;
            ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, x)
                .verify(signing_input.as_bytes(), &sig)
                .map_err(|_| "invalid DPoP signature".to_string())?;
        }
        "ES256" => {
            if jwk_str(jwk, "kty") != Some("EC") || jwk_str(jwk, "crv") != Some("P-256") {
                return Err("ES256 requires an EC/P-256 jwk".to_string());
            }
            let x = decode_jwk_coord(jwk_str(jwk, "x").unwrap_or(""), 32)?;
            let y = decode_jwk_coord(jwk_str(jwk, "y").unwrap_or(""), 32)?;
            let mut point = Vec::with_capacity(65);
            point.push(0x04);
            point.extend_from_slice(&x);
            point.extend_from_slice(&y);
            ring::signature::UnparsedPublicKey::new(&ring::signature::ECDSA_P256_SHA256_FIXED, point)
                .verify(signing_input.as_bytes(), &sig)
                .map_err(|_| "invalid DPoP signature".to_string())?;
        }
        _ => return Err("unsupported DPoP alg (expected EdDSA or ES256)".to_string()),
    }

    if let Some(want) = expected_jkt {
        if !ct_eq(want.as_bytes(), jkt.as_bytes()) {
            return Err("DPoP key does not match credential binding".to_string());
        }
    }

    // Claims.
    let htm = payload
        .get("htm")
        .and_then(Value::as_str)
        .ok_or_else(|| "DPoP htm missing".to_string())?;
    if !htm.eq_ignore_ascii_case(expected_htm.trim()) {
        return Err("DPoP htm mismatch".to_string());
    }
    let htu = payload
        .get("htu")
        .and_then(Value::as_str)
        .and_then(normalize_htu)
        .ok_or_else(|| "DPoP htu missing or invalid".to_string())?;
    let want_htu =
        normalize_htu(expected_htu).ok_or_else(|| "expected htu is invalid".to_string())?;
    if htu != want_htu {
        return Err("DPoP htu mismatch".to_string());
    }
    let iat = payload
        .get("iat")
        .and_then(Value::as_i64)
        .ok_or_else(|| "DPoP iat missing".to_string())?;
    let now = i64::try_from(now_sec).unwrap_or(i64::MAX);
    if now.saturating_sub(iat).unsigned_abs() > DPOP_IAT_SKEW_SEC {
        return Err("DPoP iat outside allowed window".to_string());
    }
    if let Some(want_ath) = expected_ath {
        let ath = payload
            .get("ath")
            .and_then(Value::as_str)
            .ok_or_else(|| "DPoP ath missing".to_string())?;
        if !ct_eq(ath.as_bytes(), want_ath.as_bytes()) {
            return Err("DPoP ath mismatch".to_string());
        }
    }
    let jti = payload
        .get("jti")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= DPOP_MAX_JTI_LEN)
        .ok_or_else(|| "DPoP jti missing or too long".to_string())?;
    if !replay_cache.check_and_insert(&format!("{jkt}|{jti}"), now_sec) {
        return Err("DPoP jti replay".to_string());
    }

    Ok(VerifiedDpop {
        jkt,
        jti: jti.to_string(),
        alg: alg.to_string(),
    })
}

/// Loopback-only local access token (`<db_dir>/local-access-token`, mode `0600` on Unix).
#[derive(Debug, Clone)]
pub struct LocalAccessToken {
    token: String,
    path: Option<std::path::PathBuf>,
}

impl LocalAccessToken {
    /// In-memory token that is never written to disk (used for `:memory:` databases).
    pub fn ephemeral() -> Self {
        Self {
            token: generate_random_hex(32),
            path: None,
        }
    }

    /// Load or create the token next to a file-backed DB (ephemeral for `:memory:`).
    pub fn load_or_create(db_path: &std::path::Path) -> Result<Self, String> {
        if db_path.to_string_lossy() == ":memory:" {
            return Ok(Self::ephemeral());
        }
        let dir = match db_path.parent() {
            Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
            _ => std::path::PathBuf::from("."),
        };
        Self::load_or_create_at(&dir.join(LOCAL_ACCESS_TOKEN_FILE))
    }

    pub fn load_or_create_at(path: &std::path::Path) -> Result<Self, String> {
        if let Ok(existing) = std::fs::read_to_string(path) {
            let tok = existing.trim();
            if tok.len() >= 32 && tok.bytes().all(|b| b.is_ascii_alphanumeric()) {
                restrict_permissions(path)?;
                return Ok(Self {
                    token: tok.to_string(),
                    path: Some(path.to_path_buf()),
                });
            }
        }
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| format!("create {}: {e}", parent.display()))?;
            }
        }
        let token = generate_random_hex(32);
        write_secret_file(path, &token)?;
        Ok(Self {
            token,
            path: Some(path.to_path_buf()),
        })
    }

    pub fn path(&self) -> Option<&std::path::Path> {
        self.path.as_deref()
    }

    pub fn token(&self) -> &str {
        &self.token
    }

    /// Constant-time comparison against a presented bearer token.
    pub fn matches(&self, presented: &str) -> bool {
        ct_eq(self.token.as_bytes(), presented.trim().as_bytes())
    }
}

#[cfg(unix)]
fn restrict_permissions(path: &std::path::Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
        .map_err(|e| format!("chmod 0600 {}: {e}", path.display()))
}

#[cfg(not(unix))]
fn restrict_permissions(_path: &std::path::Path) -> Result<(), String> {
    Ok(())
}

#[cfg(unix)]
fn write_secret_file(path: &std::path::Path, contents: &str) -> Result<(), String> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)
        .map_err(|e| format!("write {}: {e}", path.display()))?;
    f.write_all(contents.as_bytes())
        .map_err(|e| format!("write {}: {e}", path.display()))?;
    restrict_permissions(path)
}

#[cfg(not(unix))]
fn write_secret_file(path: &std::path::Path, contents: &str) -> Result<(), String> {
    std::fs::write(path, contents).map_err(|e| format!("write {}: {e}", path.display()))
}

/// Generate a human-friendly `XXXX-XXXX` Crockford Base32 pairing code (40 bits of entropy).
pub fn generate_pairing_code() -> String {
    let mut raw = [0u8; 5];
    rand::thread_rng().fill_bytes(&mut raw);
    let mut bits: u64 = 0;
    for b in raw {
        bits = (bits << 8) | u64::from(b);
    }
    let mut out = String::with_capacity(9);
    for i in 0..8 {
        if i == 4 {
            out.push('-');
        }
        let idx = ((bits >> (35 - 5 * i)) & 31) as usize;
        out.push(CROCKFORD_ALPHABET[idx] as char);
    }
    out
}

/// Normalize user-entered pairing codes: strip hyphens/whitespace, uppercase, Crockford aliases.
pub fn normalize_pairing_code(raw: &str) -> String {
    raw.chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .map(|c| match c.to_ascii_uppercase() {
            'O' => '0',
            'I' | 'L' => '1',
            other => other,
        })
        .collect()
}

/// SHA-256 hex digest of the normalized pairing code (what gets persisted).
pub fn hash_pairing_code(raw: &str) -> String {
    hex::encode(Sha256::digest(normalize_pairing_code(raw).as_bytes()))
}

/// Whether a normalized pairing code has the expected shape (8 Crockford chars).
pub fn is_well_formed_pairing_code(raw: &str) -> bool {
    let n = normalize_pairing_code(raw);
    n.len() == 8 && n.bytes().all(|b| CROCKFORD_ALPHABET.contains(&b))
}

/// Test-only DPoP signing helpers (zero committed private keys: keys are generated per test).
#[cfg(test)]
pub(crate) mod test_support {
    use super::*;
    use ring::rand::SystemRandom;
    use ring::signature::{
        EcdsaKeyPair, Ed25519KeyPair, KeyPair, ECDSA_P256_SHA256_FIXED_SIGNING,
    };

    #[allow(dead_code)]
    pub enum TestKey {
        Ed(Ed25519KeyPair),
        Es(EcdsaKeyPair),
    }

    #[allow(dead_code)]
    impl TestKey {
        pub fn ed25519() -> Self {
            let rng = SystemRandom::new();
            let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
            TestKey::Ed(Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap())
        }

        pub fn p256() -> Self {
            let rng = SystemRandom::new();
            let pkcs8 =
                EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &rng).unwrap();
            TestKey::Es(
                EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, pkcs8.as_ref(), &rng)
                    .unwrap(),
            )
        }

        pub fn alg(&self) -> &'static str {
            match self {
                TestKey::Ed(_) => "EdDSA",
                TestKey::Es(_) => "ES256",
            }
        }

        pub fn jwk(&self) -> Value {
            match self {
                TestKey::Ed(k) => json!({
                    "kty": "OKP", "crv": "Ed25519",
                    "x": base64url_encode(k.public_key().as_ref()),
                }),
                TestKey::Es(k) => {
                    let pt = k.public_key().as_ref();
                    json!({
                        "kty": "EC", "crv": "P-256",
                        "x": base64url_encode(&pt[1..33]),
                        "y": base64url_encode(&pt[33..65]),
                    })
                }
            }
        }

        pub fn jkt(&self) -> String {
            compute_jwk_thumbprint(&self.jwk()).unwrap()
        }

        /// Sign an arbitrary header/payload pair (tests tamper with claims through this).
        pub fn sign_raw(&self, header: &Value, payload: &Value) -> String {
            let h = base64url_encode(&serde_json::to_vec(header).unwrap());
            let p = base64url_encode(&serde_json::to_vec(payload).unwrap());
            let input = format!("{h}.{p}");
            let sig = match self {
                TestKey::Ed(k) => k.sign(input.as_bytes()).as_ref().to_vec(),
                TestKey::Es(k) => k
                    .sign(&SystemRandom::new(), input.as_bytes())
                    .unwrap()
                    .as_ref()
                    .to_vec(),
            };
            format!("{input}.{}", base64url_encode(&sig))
        }

        /// Build a standard well-formed proof for `htm`/`htu` at `iat` with a fresh `jti`.
        pub fn proof(&self, htm: &str, htu: &str, ath: Option<&str>, iat: u64) -> String {
            self.proof_with_jti(htm, htu, ath, iat, &generate_random_hex(12))
        }

        pub fn proof_with_jti(
            &self,
            htm: &str,
            htu: &str,
            ath: Option<&str>,
            iat: u64,
            jti: &str,
        ) -> String {
            let header = json!({"typ": "dpop+jwt", "alg": self.alg(), "jwk": self.jwk()});
            let mut payload = json!({"htm": htm, "htu": htu, "iat": iat, "jti": jti});
            if let Some(a) = ath {
                payload["ath"] = json!(a);
            }
            self.sign_raw(&header, &payload)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    // Pre-signed public JWK + RS256 test vectors (zero private keys in repository).
    const TEST_TEAM: &str = "example-team";
    const TEST_ISSUER: &str = "https://example-team.cloudflareaccess.com";
    const TEST_AUD: &str = "aud-tag-1234567890";
    const TEST_NOW: u64 = 1_800_000_000;

    const JWK_1_JSON: &str = r#"{"keys":[{"kid":"kid-1","kty":"RSA","alg":"RS256","use":"sig","n":"jG_Q9o7AksfVPTfQ2suRe_pBTpxx5vaxITtVtqBJhtooGEOexmJrits48eP6y1EURHrEAd2iX9GATeEnYQLOvq60kDHCyleMQAfBYZjafcGwftKgzOS7OM-iVGflgpSw0bWbWDYsykYRy-nUzSw9YpGFG2ULHamTDhC1sx0GSsc5Wu4DQjLsxYz0_uJ6wgLztBZHv4VY38Y0qm5s7uXLg6MawtnfhoqAiuTcx4xUTNdafTdVGJdjEDe1kGdFXHVwr8QLV3Ra6ISgkP8HnQ6-ubQnggNowq9P_xEB3Q4aNR5Py9P2OkNXAfph7JIBkLsd21nbeOqD1pF8jUGnHabjYw","e":"AQAB"}],"public_cert":{"kid":"kid-1","cert":"unused"},"public_certs":[]}"#;

    const JWK_1_AND_2_JSON: &str = r#"{"keys":[{"kid":"kid-1","kty":"RSA","alg":"RS256","use":"sig","n":"jG_Q9o7AksfVPTfQ2suRe_pBTpxx5vaxITtVtqBJhtooGEOexmJrits48eP6y1EURHrEAd2iX9GATeEnYQLOvq60kDHCyleMQAfBYZjafcGwftKgzOS7OM-iVGflgpSw0bWbWDYsykYRy-nUzSw9YpGFG2ULHamTDhC1sx0GSsc5Wu4DQjLsxYz0_uJ6wgLztBZHv4VY38Y0qm5s7uXLg6MawtnfhoqAiuTcx4xUTNdafTdVGJdjEDe1kGdFXHVwr8QLV3Ra6ISgkP8HnQ6-ubQnggNowq9P_xEB3Q4aNR5Py9P2OkNXAfph7JIBkLsd21nbeOqD1pF8jUGnHabjYw","e":"AQAB"},{"kid":"kid-2","kty":"RSA","alg":"RS256","use":"sig","n":"4_MUhyRassvi_XnCcfc8wbuTe3vzjp5BRyU8tIc3yRF4Np8ej6EE_dnWNIA53b0J1EwWef1CcCGCg5izzulfsns5YfWW8A3_advGe2nFy2715bJ0qISru0DgppltuZ1lh8oViSm0ISV6S1DXV-7ALFRBlNBoXsVBAfYYmquKUSQsBeQqbF7fEuz6LCbu-0KzkFLPZaGxsTs4Eu8f8RwXhOcPFuAYHopz_lN-chg9fmdHHqk_H0BKVjhszxPC2lz5msnujvNd0Jux4Eo-P3LIDVFG3NE4S-r0bOEcGoPhOI_RR3QtuYbUg3CMVTs86uUxv_jDxZIm3pTlcb9egbGp8w","e":"AQAB"}]}"#;

    const JWT_VALID_K1: &str = "eyJhbGciOiJSUzI1NiIsImtpZCI6ImtpZC0xIiwidHlwIjoiSldUIn0.eyJpc3MiOiJodHRwczovL2V4YW1wbGUtdGVhbS5jbG91ZGZsYXJlYWNjZXNzLmNvbSIsImF1ZCI6WyJhdWQtdGFnLTEyMzQ1Njc4OTAiXSwiZW1haWwiOiJvd25lckBleGFtcGxlLmNvbSIsImlhdCI6MTc5OTk5OTk0MCwibmJmIjoxNzk5OTk5OTQwLCJleHAiOjE4MDAwMDM2MDAsInR5cGUiOiJhcHAifQ.GSMBbHsVodmbk5z4H4biBOPdkrp5bfJ-F8ljryVvoAl1m-Q6hIm9weVIixae6jWfjKQzthfyRfVM9h6KTXACp__2nGTkbANbRB5CzTw8LnE1xRUhMuyHmsXJCz2oxrl0JCHc8zvePEpaBc9In-Xeg4OW_A9PzSNpr30xro6rp1IIdglni3hG0WxdQyOdeTNtAesOerF9heopL_z7u8G9Oz1duIIhM2LNyGadGVGJbAzkeJcF2-0XQTJ3X49q7tl4Ang9gRhNV-dVFxaCvY9GrJa9MWmlwvem0DNNTqvjZ65CKoT7TwznbLtYSt5bHfnTV3PSUNGMfutsUTuMqbg0qw";
    const JWT_VALID_K1_STR_AUD: &str = "eyJhbGciOiJSUzI1NiIsImtpZCI6ImtpZC0xIiwidHlwIjoiSldUIn0.eyJpc3MiOiJodHRwczovL2V4YW1wbGUtdGVhbS5jbG91ZGZsYXJlYWNjZXNzLmNvbS8iLCJhdWQiOiJhdWQtdGFnLTEyMzQ1Njc4OTAiLCJlbWFpbCI6Ik93bmVyQEV4YW1wbGUuQ09NIiwiaWF0IjoxNzk5OTk5OTQwLCJleHAiOjE4MDAwMDM2MDB9.V2sAyFGxrw_g60Xex1rFU1vUrwIe8lPMdfIg-qtqJvd7op5NQzzzkIWLPjl2fcWdSegNuVz90vZJBGyggSqgWu1xmF5KVgMx1IHaiSx8PJxH4siTYHqluXauCFwLc2DaIXepTcPQ1VlvvNjYoQxIuBvRxANyx8huV1I1FpxyMvtDn79V_2up0Qz8xeXberO7dITg_cXDj9NOBA_s_AGPx1sGXzoJx1E1wA7i49TjteHkQtESix8ZEINOk-_uojmzJ-bk1Mv8g201qcUqRl4dx7tsYUcyerhbaiBe4-0R59mgnCSF6I9As1MyLMfb5FGmsSR3SgjmoIp3v11j34TdHw";
    const JWT_VALID_K2: &str = "eyJhbGciOiJSUzI1NiIsImtpZCI6ImtpZC0yIiwidHlwIjoiSldUIn0.eyJpc3MiOiJodHRwczovL2V4YW1wbGUtdGVhbS5jbG91ZGZsYXJlYWNjZXNzLmNvbSIsImF1ZCI6WyJhdWQtdGFnLTEyMzQ1Njc4OTAiXSwiZW1haWwiOiJvd25lckBleGFtcGxlLmNvbSIsImlhdCI6MTc5OTk5OTk0MCwiZXhwIjoxODAwMDAzNjAwfQ.wXMctEkInNjsH21hvvl5q49EDfxsmA8VSVLK3jL8S9-Tc1KlfdTiLg1DtFeHJdLRvh93iBK2VfXCWorpygbmvVVyJPsY4Sv7rLM3e5BuX_rY1lZAVniuHpwjFjsIWOwnyz30xHKKrN8qLwQadsJPpV7pbSNBJRzWqZIrM9LPMUXrGTuec6Jj3k72Ue8Fe65jWO_FDTcsRfNg0lK8G70ueKZp7Jo4tTpglhcwv6SvkpWfrk4MHKUfOCK9ob-sofFi0t7ewpwHr4bzAyynaN_Ql8UI7WIULm65cukT4gczZaRvNMftX-jdckbAKH7QtdFzTmOP4oeyc2i04d9dJwKjeQ";
    const JWT_WRONG_EMAIL: &str = "eyJhbGciOiJSUzI1NiIsImtpZCI6ImtpZC0xIiwidHlwIjoiSldUIn0.eyJpc3MiOiJodHRwczovL2V4YW1wbGUtdGVhbS5jbG91ZGZsYXJlYWNjZXNzLmNvbSIsImF1ZCI6WyJhdWQtdGFnLTEyMzQ1Njc4OTAiXSwiZW1haWwiOiJpbnRydWRlckBleGFtcGxlLmNvbSIsImlhdCI6MTc5OTk5OTk0MCwiZXhwIjoxODAwMDAzNjAwfQ.DkZwFZFe23UoEK97UH7wp3T9ENFKCQy6EsiQLpBQyelk_XrOLX3FmUCwD0ODzz2b1eSaxvum2U5ceOUAoPDTF6KQJFo89Cuxzn8Y0yq-7OK_Ausx5QdkeJN0aoIvZNuRG87uMbQ8KJ3eazC3VZaQcaoJb0rxduHFlTzR_6GqxWIPqKAnC5zu9SJSNKaTzOWmGZNAtYAi7T3FVVoe3QqK0_3wLqK5aKUyitO2c_ONJx6AqQ5q0e59DNGR6JIi8jT5C0lWZDbUULaW2_UWzQOhW2cds9yB2Ffmw0Zp3uSBDbzlC-Xo-J6pO1znW8_D6CNk9zv8b8lWuKRISf2GKNze-A";
    const JWT_WRONG_AUD: &str = "eyJhbGciOiJSUzI1NiIsImtpZCI6ImtpZC0xIiwidHlwIjoiSldUIn0.eyJpc3MiOiJodHRwczovL2V4YW1wbGUtdGVhbS5jbG91ZGZsYXJlYWNjZXNzLmNvbSIsImF1ZCI6WyJvdGhlci1hdWQiXSwiZW1haWwiOiJvd25lckBleGFtcGxlLmNvbSIsImlhdCI6MTc5OTk5OTk0MCwiZXhwIjoxODAwMDAzNjAwfQ.OWCCJxThXxL3e-lmze7sECU2roPinOO6DYf_lL501ULa3QiYl43VbSylf6ADqTF4CUaPdVI1-I1y7gex3mYflyV9pZCleMTRUxwpzEqDA1k4WaoPIEpbUvc0ksA1e95VdubSROlsAp-Ff24MCU6bHOmXbQANXNSlQSBKFAPEAl1IGNNfws9UsKYES-qFz121TITN87Tx5X_H9oHOmhmO6ybtbYVbxEWVgBMuIR100Un8Qs_Apl_h22Kv5k9YqVbgSox9XWpZxZD1anFbHKWAvXGTanQlTKtFxYfjLBJw5KRqyHIaBG3Apl-7-yxl32M3KlmPvhdR2YmjgcpTldFMNw";
    const JWT_WRONG_ISS: &str = "eyJhbGciOiJSUzI1NiIsImtpZCI6ImtpZC0xIiwidHlwIjoiSldUIn0.eyJpc3MiOiJodHRwczovL290aGVyLXRlYW0uY2xvdWRmbGFyZWFjY2Vzcy5jb20iLCJhdWQiOlsiYXVkLXRhZy0xMjM0NTY3ODkwIl0sImVtYWlsIjoib3duZXJAZXhhbXBsZS5jb20iLCJpYXQiOjE3OTk5OTk5NDAsImV4cCI6MTgwMDAwMzYwMH0.JUPq27f6Q3vBA_o5dNsy_f-_dCosXKqHtgoQ83DAtZBJHwOCjsjopZSamlyrXxheuRLu619GaEYaXMIrjNGF4pHy01JSzZLCasK1DZ91NhsjCPdR-Z1leTO-ff0C_h39jypUQNm37uWrzlO9gNd2Zhr6Y41QcYI46n8ul9iCfyjOHt1FsbKSxzWHfNvY4vJ0Mv7tLr3hDu4jAd6vZIcnzs_deMdHwYqBTPOfNOWYyShxugICnt3rmYjWylN5oKB1d63e4C-NQKGg245pywmiCZZDjS3lFeushMWcqsSQU5l9dQ1e7a0fyDuD8IfkfUOPK_W9TQ4rkEfMrEvJxAQJnA";
    const JWT_FUTURE_NBF: &str = "eyJhbGciOiJSUzI1NiIsImtpZCI6ImtpZC0xIiwidHlwIjoiSldUIn0.eyJpc3MiOiJodHRwczovL2V4YW1wbGUtdGVhbS5jbG91ZGZsYXJlYWNjZXNzLmNvbSIsImF1ZCI6WyJhdWQtdGFnLTEyMzQ1Njc4OTAiXSwiZW1haWwiOiJvd25lckBleGFtcGxlLmNvbSIsIm5iZiI6MTgwMDAwMDYwMCwiZXhwIjoxODAwMDAzNjAwfQ.FXcfH6kZFPffXyZIxJXYtWnkRPA7lwN88x2a_6e3KzsgX-UPy0NfQdF5KRMzes5ei8CEAdLMPbbLAbWhgkzySKMd0IrIfGE8HOvovTX-ZKqyzS0uSTqLGr3cjG4WaH9pXerUjLYxnoXeAnEhjO-KYRTX0k3joWkX7l51DS_IAaBDZVTL__Km7HzEADdgthNFgBVEPnVzLDxZA5XCw6Xytzp3neQlsUqcTgNFwpUv6rv6IEbwGeBQF0nFzNyyEav-T5Yw7KEq69AJA3Nahyf7zCL-r9KDBCyi2PZuNqPQD4QvlFx3TP8qXn7RX_8yZ_c4_Faz17L37SnqwAfHp_nX8A";
    const JWT_UNKNOWN_KID: &str = "eyJhbGciOiJSUzI1NiIsImtpZCI6ImtpZC11bmtub3duIiwidHlwIjoiSldUIn0.eyJpc3MiOiJodHRwczovL2V4YW1wbGUtdGVhbS5jbG91ZGZsYXJlYWNjZXNzLmNvbSIsImF1ZCI6WyJhdWQtdGFnLTEyMzQ1Njc4OTAiXSwiZW1haWwiOiJvd25lckBleGFtcGxlLmNvbSIsImV4cCI6MTgwMDAwMzYwMH0.OuUP3pOrk0dD__CHOAowEOP2x1x4Aocn953YzE-hzsQIiIw6lxSK1Al2PrGFgRV_LCBiggqK34DMW9byKjBSASuPj7Xvi5MK4yzhFFSasXlvl73sthdmibTnjEBpBz9dg7nEni7jXkXWaMWYLvUIdVkHotkBYG-8j99Wx7nIrAVoJZ6KIo8XJYFah0ycAOvuu6qeMsOd0bc513i-Zx0WW7bgmKJT3iCjomkvjNcNYJEPf11q59i-pxb27gxu-3CPM44QIAwgMhvJ3PWpBQbkj6pGOWXWF3HMO_XGqqRVw1WynIzuKwS0UdjnqKs7eySKqluIzhrq40XtdKmZNXmfVg";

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

    fn make_cf_cfg(allowed_emails: &[&str]) -> AuthConfig {
        AuthConfig {
            mode: AuthMode::Cloudflare,
            cf_allowed_emails: allowed_emails.iter().map(|s| (*s).to_string()).collect(),
            cf_aud: Some(TEST_AUD.to_string()),
            cf_team_domain: Some(TEST_TEAM.to_string()),
            ..AuthConfig::default()
        }
        .normalized()
    }

    fn static_fetcher(body: &'static str) -> CfJwksFetcher {
        Arc::new(move |_| Ok(body.to_string()))
    }

    #[test]
    fn normalize_cf_issuer_enforces_ssrf_safe_https_host() {
        assert_eq!(
            normalize_cf_issuer("my-team").unwrap(),
            "https://my-team.cloudflareaccess.com"
        );
        assert_eq!(
            normalize_cf_issuer("My-Team.cloudflareaccess.com").unwrap(),
            "https://my-team.cloudflareaccess.com"
        );
        assert_eq!(
            normalize_cf_issuer("https://my-team.cloudflareaccess.com/").unwrap(),
            "https://my-team.cloudflareaccess.com"
        );

        // SSRF / scheme / path / query / userinfo / IP / malformed rejections
        assert!(normalize_cf_issuer("").is_err());
        assert!(normalize_cf_issuer("http://my-team.cloudflareaccess.com").is_err());
        assert!(normalize_cf_issuer("https://my-team.cloudflareaccess.com/path").is_err());
        assert!(normalize_cf_issuer("https://my-team.cloudflareaccess.com?foo=bar").is_err());
        assert!(normalize_cf_issuer("https://my-team.cloudflareaccess.com#frag").is_err());
        assert!(normalize_cf_issuer("https://user@my-team.cloudflareaccess.com").is_err());
        assert!(normalize_cf_issuer("https://my-team.cloudflareaccess.com:8443").is_err());
        assert!(normalize_cf_issuer("https://169.254.169.254").is_err());
        assert!(normalize_cf_issuer("127.0.0.1").is_err());
        assert!(normalize_cf_issuer("ftp://my-team.cloudflareaccess.com").is_err());
        assert!(normalize_cf_issuer("-bad.cloudflareaccess.com").is_err());
        assert!(normalize_cf_issuer("a..b.cloudflareaccess.com").is_err());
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
    fn cloudflare_rs256_jwt_verification_and_rejections() {
        let cfg = make_cf_cfg(&["owner@example.com"]);
        let verifier = CfJwksVerifier::with_fetcher(
            format!("{TEST_ISSUER}/cdn-cgi/access/certs"),
            static_fetcher(JWK_1_JSON),
        );

        // 1. Valid RS256 JWT via Cf-Access-Jwt-Assertion header (matching email header)
        let req_header = make_req(&[
            ("Cf-Access-Jwt-Assertion", JWT_VALID_K1),
            ("Cf-Access-Authenticated-User-Email", "OWNER@example.com"),
        ]);
        let id = cfg
            .verify_cloudflare_request_with_verifier_at(&req_header, TEST_NOW, Some(&verifier))
            .expect("valid RS256 CF header");
        assert_eq!(id.user, "owner@example.com");
        assert_eq!(id.provider, "cloudflare");

        // 2. Valid RS256 JWT via CF_Authorization cookie
        let cookie_val = format!("other=1; CF_Authorization={JWT_VALID_K1}; foo=bar");
        let req_cookie = make_req(&[("Cookie", &cookie_val)]);
        let id_cookie = cfg
            .verify_cloudflare_request_with_verifier_at(&req_cookie, TEST_NOW, Some(&verifier))
            .expect("valid RS256 CF cookie");
        assert_eq!(id_cookie.user, "owner@example.com");

        // 3. String aud + trailing-slash iss + mixed-case email passes via one-shot fetcher helper
        let id_str_aud = cfg
            .verify_cloudflare_jwt_with_jwks_at(
                JWT_VALID_K1_STR_AUD,
                None,
                TEST_NOW,
                static_fetcher(JWK_1_JSON),
            )
            .expect("valid string-aud RS256 JWT");
        assert_eq!(id_str_aud.user, "Owner@Example.COM");

        // 4. Tampered signature rejected
        let mut tampered_sig = JWT_VALID_K1.to_string();
        let last = tampered_sig.pop().unwrap();
        tampered_sig.push(if last == 'A' { 'B' } else { 'A' });
        assert!(cfg
            .verify_cloudflare_jwt_with_verifier_at(&tampered_sig, None, TEST_NOW, Some(&verifier))
            .is_none());

        // 5. Tampered payload rejected
        let parts: Vec<&str> = JWT_VALID_K1.split('.').collect();
        let forged_payload = base64url_encode(
            br#"{"iss":"https://example-team.cloudflareaccess.com","aud":["aud-tag-1234567890"],"email":"owner@example.com","exp":1800003600,"admin":true}"#,
        );
        let tampered_body = format!("{}.{}.{}", parts[0], forged_payload, parts[2]);
        assert!(cfg
            .verify_cloudflare_jwt_with_verifier_at(
                &tampered_body,
                None,
                TEST_NOW,
                Some(&verifier)
            )
            .is_none());

        // 6. alg: none rejected
        let none_hdr = base64url_encode(br#"{"alg":"none","kid":"kid-1","typ":"JWT"}"#);
        let forged_none = format!("{none_hdr}.{}.{}", parts[1], parts[2]);
        assert!(cfg
            .verify_cloudflare_jwt_with_verifier_at(&forged_none, None, TEST_NOW, Some(&verifier))
            .is_none());

        // 7. Missing kid rejected
        let no_kid_hdr = base64url_encode(br#"{"alg":"RS256","typ":"JWT"}"#);
        let forged_no_kid = format!("{no_kid_hdr}.{}.{}", parts[1], parts[2]);
        assert!(cfg
            .verify_cloudflare_jwt_with_verifier_at(
                &forged_no_kid,
                None,
                TEST_NOW,
                Some(&verifier)
            )
            .is_none());

        // 8. Oversized JWT (> 8192 bytes) rejected
        let huge_jwt = format!("{}.{}.{}", parts[0], parts[1], "A".repeat(MAX_CF_JWT_BYTES));
        assert!(cfg
            .verify_cloudflare_jwt_with_verifier_at(&huge_jwt, None, TEST_NOW, Some(&verifier))
            .is_none());

        // 9. Unknown kid rejected
        assert!(cfg
            .verify_cloudflare_jwt_with_verifier_at(
                JWT_UNKNOWN_KID,
                None,
                TEST_NOW,
                Some(&verifier)
            )
            .is_none());

        // 10. Expired JWT rejected beyond 60s skew, accepted at exact 60s skew boundary
        assert!(cfg
            .verify_cloudflare_jwt_with_verifier_at(
                JWT_VALID_K1,
                None,
                TEST_NOW + 3600 + CF_JWT_CLOCK_SKEW_SECS,
                Some(&verifier)
            )
            .is_some());
        assert!(cfg
            .verify_cloudflare_jwt_with_verifier_at(
                JWT_VALID_K1,
                None,
                TEST_NOW + 3600 + CF_JWT_CLOCK_SKEW_SECS + 1,
                Some(&verifier)
            )
            .is_none());

        // 11. Future nbf rejected (nbf = TEST_NOW + 600), accepted once within 60s skew
        assert!(cfg
            .verify_cloudflare_jwt_with_verifier_at(
                JWT_FUTURE_NBF,
                None,
                TEST_NOW,
                Some(&verifier)
            )
            .is_none());
        assert!(cfg
            .verify_cloudflare_jwt_with_verifier_at(
                JWT_FUTURE_NBF,
                None,
                TEST_NOW + 600 - CF_JWT_CLOCK_SKEW_SECS,
                Some(&verifier)
            )
            .is_some());

        // 12. Wrong aud rejected
        assert!(cfg
            .verify_cloudflare_jwt_with_verifier_at(
                JWT_WRONG_AUD,
                None,
                TEST_NOW,
                Some(&verifier)
            )
            .is_none());

        // 13. Wrong iss rejected
        assert!(cfg
            .verify_cloudflare_jwt_with_verifier_at(
                JWT_WRONG_ISS,
                None,
                TEST_NOW,
                Some(&verifier)
            )
            .is_none());

        // 14. Email not in whitelist rejected
        assert!(cfg
            .verify_cloudflare_jwt_with_verifier_at(
                JWT_WRONG_EMAIL,
                None,
                TEST_NOW,
                Some(&verifier)
            )
            .is_none());

        // 15. Header email vs JWT email mismatch rejected (even if both are whitelisted)
        let multi_cfg = make_cf_cfg(&["owner@example.com", "spoofed@example.com"]);
        assert!(multi_cfg
            .verify_cloudflare_jwt_with_verifier_at(
                JWT_VALID_K1,
                Some("spoofed@example.com"),
                TEST_NOW,
                Some(&verifier)
            )
            .is_none());
    }

    #[test]
    fn cloudflare_jwks_cache_hit_rotation_cooldown_and_fail_closed() {
        let calls = Arc::new(AtomicUsize::new(0));
        let calls_ref = Arc::clone(&calls);
        let verifier = CfJwksVerifier::with_fetcher(
            format!("{TEST_ISSUER}/cdn-cgi/access/certs"),
            Arc::new(move |_| {
                let n = calls_ref.fetch_add(1, Ordering::SeqCst);
                if n == 0 {
                    Ok(JWK_1_JSON.to_string())
                } else {
                    Ok(JWK_1_AND_2_JSON.to_string())
                }
            }),
        );
        let cfg = make_cf_cfg(&["owner@example.com"]);

        // First verification fetches JWKS (call #1)
        assert!(cfg
            .verify_cloudflare_jwt_with_verifier_at(JWT_VALID_K1, None, TEST_NOW, Some(&verifier))
            .is_some());
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        // Second verification hits warm cache (still 1 fetch)
        assert!(cfg
            .verify_cloudflare_jwt_with_verifier_at(JWT_VALID_K1, None, TEST_NOW, Some(&verifier))
            .is_some());
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        // Unknown kid within 30s cooldown is rejected WITHOUT hitting fetcher (DoS protection)
        assert!(cfg
            .verify_cloudflare_jwt_with_verifier_at(JWT_VALID_K2, None, TEST_NOW, Some(&verifier))
            .is_none());
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        // Once 30s unknown-kid cooldown elapses, kid-2 triggers refresh (call #2) and succeeds
        verifier.cache.lock().unwrap().last_attempt =
            Some(Instant::now() - Duration::from_secs(60));
        let rotated = cfg
            .verify_cloudflare_jwt_with_verifier_at(JWT_VALID_K2, None, TEST_NOW, Some(&verifier))
            .expect("rotated kid-2 should pass after JWKS refresh");
        assert_eq!(rotated.user, "owner@example.com");
        assert_eq!(calls.load(Ordering::SeqCst), 2);

        // Subsequent unknown-kid spam right after refresh is throttled (no call #3)
        assert!(cfg
            .verify_cloudflare_jwt_with_verifier_at(
                JWT_UNKNOWN_KID,
                None,
                TEST_NOW,
                Some(&verifier)
            )
            .is_none());
        assert_eq!(calls.load(Ordering::SeqCst), 2);

        // Empty cache + JWKS fetch outage fails closed
        let failing_verifier = CfJwksVerifier::with_fetcher(
            format!("{TEST_ISSUER}/cdn-cgi/access/certs"),
            Arc::new(|_| Err("network unreachable".to_string())),
        );
        assert!(cfg
            .verify_cloudflare_jwt_with_verifier_at(
                JWT_VALID_K1,
                None,
                TEST_NOW,
                Some(&failing_verifier)
            )
            .is_none());
    }

    #[test]
    fn rate_key_uses_only_addresses_the_client_cannot_choose() {
        let req = make_req(&[
            ("CF-Connecting-IP", "192.0.2.1"),
            ("X-Forwarded-For", "10.0.0.1, 198.51.100.7"),
        ]);
        // Disabled: forwarding headers are ignored even from loopback peers.
        assert_eq!(client_rate_key(&req, "203.0.113.9", false), "203.0.113.9");
        assert_eq!(client_rate_key(&req, "127.0.0.1", false), "127.0.0.1");
        assert_eq!(client_rate_key(&req, "::ffff:127.0.0.1", false), "::ffff:127.0.0.1");

        // Enabled with default (empty) allowlist: only loopback peers are trusted.
        assert_eq!(client_rate_key(&req, "127.0.0.1", true), "198.51.100.7");
        assert_eq!(client_rate_key(&req, "::ffff:127.0.0.1", true), "198.51.100.7");
        assert_eq!(client_rate_key(&req, "::1", true), "198.51.100.7");
        assert_eq!(client_rate_key(&req, "172.18.0.3", true), "172.18.0.3");
        assert_eq!(client_rate_key(&req, "203.0.113.9", true), "203.0.113.9");

        // Enabled with explicit allowlist: only matching peers are trusted.
        let proxies = parse_trusted_proxy_ips("172.18.0.0/16, 2001:db8::1").unwrap();
        assert_eq!(
            client_rate_key_with_proxies(&req, "172.18.0.3", true, &proxies),
            "198.51.100.7"
        );
        assert_eq!(
            client_rate_key_with_proxies(&req, "2001:db8::1", true, &proxies),
            "198.51.100.7"
        );
        assert_eq!(
            client_rate_key_with_proxies(&req, "127.0.0.1", true, &proxies),
            "127.0.0.1"
        );
        assert_eq!(
            client_rate_key_with_proxies(&req, "172.19.0.1", true, &proxies),
            "172.19.0.1"
        );
        // Flag still required even if peer is in allowlist.
        assert_eq!(
            client_rate_key_with_proxies(&req, "172.18.0.3", false, &proxies),
            "172.18.0.3"
        );

        let junk = make_req(&[("X-Forwarded-For", "198.51.100.7, not-an-ip")]);
        assert_eq!(client_rate_key(&junk, "127.0.0.1", true), "127.0.0.1");
        assert_eq!(client_rate_key(&make_req(&[]), "127.0.0.1", true), "127.0.0.1");
        assert!(parse_trusted_proxy_ips("not-an-ip").is_err());
        assert!(parse_trusted_proxy_ips("10.0.0.0/33").is_err());
    }

    #[test]
    fn rate_limiter_forgets_expired_keys_instead_of_growing() {
        let limiter = LoginRateLimiter::new(5, 60);
        for i in 0..MAX_LOGIN_RATE_KEYS {
            limiter.record_failure_at(&format!("old-{i}"), 1_000);
        }
        limiter.record_failure_at("new", 2_000);
        assert_eq!(limiter.attempts.lock().unwrap().len(), 1);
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

    // ------------------------------------------------------------------
    // RFC 9449 DPoP, RFC 7638 thumbprints, pairing codes (BB-02/BB-03)
    // ------------------------------------------------------------------

    use test_support::TestKey;

    #[test]
    fn jwk_thumbprint_matches_rfc7638_canonical_hash() {
        // RFC 8037 Appendix A example Ed25519 public JWK thumbprint,
        // verified against the canonical {"crv","kty","x"} SHA-256 form.
        let jwk = json!({
            "kty": "OKP", "crv": "Ed25519",
            "x": "11qYAYKxCrfVS_7TyWQHOg7hcvPapiMlrwIaaPcHURo",
        });
        assert_eq!(
            compute_jwk_thumbprint(&jwk).unwrap(),
            "kPrK_qmxVWaYVA9wwBF6Iuo3vVzz7TxHCTwXBygrS4k"
        );
        // Key-member order in the input JSON must not matter.
        let shuffled = json!({
            "x": "11qYAYKxCrfVS_7TyWQHOg7hcvPapiMlrwIaaPcHURo",
            "crv": "Ed25519",
            "kty": "OKP",
        });
        assert_eq!(compute_jwk_thumbprint(&jwk), compute_jwk_thumbprint(&shuffled));

        // EC P-256 independent recomputation (32-byte coordinates).
        let ec = json!({
            "kty": "EC", "crv": "P-256",
            "x": "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8",
            "y": "ICEiIyQlJicoKSorLC0uLzAxMjM0NTY3ODk6Ozw9Pj8",
        });
        let canonical = r#"{"crv":"P-256","kty":"EC","x":"AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8","y":"ICEiIyQlJicoKSorLC0uLzAxMjM0NTY3ODk6Ozw9Pj8"}"#;
        assert_eq!(
            compute_jwk_thumbprint(&ec).unwrap(),
            "0r62zgBj277RicA3LnaBKQ5_9RCDIomrlbpWjO0QTG0"
        );
        assert_eq!(
            compute_jwk_thumbprint(&ec).unwrap(),
            base64url_encode(&Sha256::digest(canonical.as_bytes()))
        );

        // Private material and unsupported curves fail closed.
        assert!(compute_jwk_thumbprint(&json!({
            "kty": "OKP", "crv": "Ed25519", "x": "11qYAYKxCrfVS_7TyWQHOg7hcvPapiMlrwIaaPcHURo", "d": "AAA"
        })).is_err());
        assert!(compute_jwk_thumbprint(&json!({
            "kty": "EC", "crv": "P-384", "x": "abc", "y": "def"
        })).is_err());    }

    #[test]
    fn dpop_ed25519_and_p256_proofs_verify() {
        for key in [TestKey::ed25519(), TestKey::p256()] {
            let cache = DpopReplayCache::new();
            let htu = "http://127.0.0.1:8787/api/tasks";
            let ath = dpop_ath("cred.example-access-token");
            let proof = key.proof("GET", htu, Some(&ath), TEST_NOW);
            let verified =
                verify_dpop_proof(&proof, "GET", htu, Some(&ath), TEST_NOW, &cache).unwrap();
            assert_eq!(verified.jkt, key.jkt());
            assert_eq!(verified.alg, key.alg());
            assert!(!verified.jti.is_empty());

            // htm matching is case-insensitive (fresh jti avoids replay rejection).
            let lower = key.proof("get", htu, Some(&ath), TEST_NOW);
            verify_dpop_proof(&lower, "GET", htu, Some(&ath), TEST_NOW, &cache)
                .expect("case-insensitive htm should verify");

            // htu normalization: query/fragment stripped, default ports dropped.
            let ported = key.proof(
                "GET",
                "http://127.0.0.1:8787/api/tasks?x=1#frag",
                Some(&ath),
                TEST_NOW,
            );
            verify_dpop_proof(&ported, "GET", htu, Some(&ath), TEST_NOW, &cache)
                .expect("normalized htu should verify");

            // No expected ath -> ath claim is simply not required.
            let no_ath = key.proof("POST", htu, None, TEST_NOW);
            verify_dpop_proof(&no_ath, "POST", htu, None, TEST_NOW, &cache).unwrap();
        }
    }

    #[test]
    fn dpop_rejects_replayed_jti() {
        let key = TestKey::ed25519();
        let cache = DpopReplayCache::new();
        let htu = "http://localhost:8787/api/access/exchange";
        let jti = "fixed-jti-for-replay-test";
        let proof = key.proof_with_jti("POST", htu, None, TEST_NOW, jti);
        verify_dpop_proof(&proof, "POST", htu, None, TEST_NOW, &cache).unwrap();
        let err =
            verify_dpop_proof(&proof, "POST", htu, None, TEST_NOW, &cache).unwrap_err();
        assert!(err.contains("replay"), "unexpected error: {err}");

        // Different key, same jti: the cache key is `jkt|jti`, so it is NOT a replay,
        // but the proof still verifies only with its own key embedded.
        let other = TestKey::p256();
        let proof2 = other.proof_with_jti("POST", htu, None, TEST_NOW, jti);
        verify_dpop_proof(&proof2, "POST", htu, None, TEST_NOW, &cache)
            .expect("same jti under a different key is not a replay");
    }

    #[test]
    fn dpop_rejects_htm_htu_ath_mismatch_and_stale_iat() {
        let key = TestKey::p256();
        let cache = DpopReplayCache::new();
        let htu = "http://127.0.0.1:8787/api/projects";
        let ath = dpop_ath("cred.token-a");
        let proof = key.proof("GET", htu, Some(&ath), TEST_NOW);

        assert!(verify_dpop_proof(&proof, "POST", htu, Some(&ath), TEST_NOW, &cache)
            .unwrap_err()
            .contains("htm"));
        assert!(verify_dpop_proof(
            &proof,
            "GET",
            "http://127.0.0.1:8787/api/tasks",
            Some(&ath),
            TEST_NOW,
            &cache
        )
        .unwrap_err()
        .contains("htu"));
        assert!(verify_dpop_proof(
            &proof,
            "GET",
            htu,
            Some(&dpop_ath("cred.token-b")),
            TEST_NOW,
            &cache
        )
        .unwrap_err()
        .contains("ath"));
        // ath required but missing in the proof.
        let no_ath_proof = key.proof("GET", htu, None, TEST_NOW);
        assert!(verify_dpop_proof(&no_ath_proof, "GET", htu, Some(&ath), TEST_NOW, &cache)
            .unwrap_err()
            .contains("ath"));
        // Stale iat (outside the ±60s window).
        let stale = key.proof("GET", htu, Some(&ath), TEST_NOW - 61);
        assert!(verify_dpop_proof(&stale, "GET", htu, Some(&ath), TEST_NOW, &cache)
            .unwrap_err()
            .contains("iat"));
        let future = key.proof("GET", htu, Some(&ath), TEST_NOW + 120);
        assert!(verify_dpop_proof(&future, "GET", htu, Some(&ath), TEST_NOW, &cache)
            .unwrap_err()
            .contains("iat"));
    }

    #[test]
    fn dpop_rejects_wrong_key_binding_and_tampering() {
        let key = TestKey::ed25519();
        let impostor = TestKey::ed25519();
        let cache = DpopReplayCache::new();
        let htu = "http://127.0.0.1:8787/api/tasks";
        let ath = dpop_ath("cred.tok");

        // Foreign key must fail the jkt binding BEFORE the jti pollutes the cache.
        let proof = key.proof("GET", htu, Some(&ath), TEST_NOW);
        assert!(
            verify_dpop_proof_for_jkt(
                &proof,
                "GET",
                htu,
                Some(&ath),
                Some(&impostor.jkt()),
                TEST_NOW,
                &cache
            )
            .unwrap_err()
            .contains("binding")
        );
        assert_eq!(cache.len(), 0, "rejected proofs must not consume jti slots");
        // The same proof then verifies fine against its real key.
        verify_dpop_proof_for_jkt(&proof, "GET", htu, Some(&ath), Some(&key.jkt()), TEST_NOW, &cache)
            .expect("legitimate binding should verify");

        // Tampered payload (claims swapped after signing) fails signature verification.
        let tampered = {
            let mut parts = proof.split('.');
            let h = parts.next().unwrap();
            let p = parts.next().unwrap();
            let sig = parts.next().unwrap();
            assert!(serde_json::from_slice::<Value>(&base64url_decode(p).unwrap()).is_ok());
            let evil = json!({
                "htm": "GET", "htu": "http://evil.example/api/tasks",
                "iat": TEST_NOW, "jti": "evil",
            });
            let ep = base64url_encode(&serde_json::to_vec(&evil).unwrap());
            format!("{h}.{ep}.{sig}")
        };
        assert!(verify_dpop_proof(&tampered, "GET", htu, None, TEST_NOW, &cache).is_err());

        // Garbage inputs fail closed without panicking.
        for bad in [
            "",
            "not-a-jwt",
            "a.b",
            "a.b.c.d",
            "....",
            &"x".repeat(9000),
        ] {
            assert!(verify_dpop_proof(bad, "GET", htu, None, TEST_NOW, &cache).is_err());
        }
    }

    #[test]
    fn dpop_rejects_private_jwk_and_bad_typ_alg() {
        let key = TestKey::p256();
        let cache = DpopReplayCache::new();
        let htu = "http://127.0.0.1:8787/api/tasks";

        // Public JWK with an injected private member must be rejected.
        let mut jwk = key.jwk();
        jwk["d"] = json!("private-key-material");
        let header = json!({"typ": "dpop+jwt", "alg": key.alg(), "jwk": jwk});
        let payload = json!({"htm": "GET", "htu": htu, "iat": TEST_NOW, "jti": "x1"});
        let proof = key.sign_raw(&header, &payload);
        assert!(verify_dpop_proof(&proof, "GET", htu, None, TEST_NOW, &cache)
            .unwrap_err()
            .contains("private"));

        // typ != dpop+jwt.
        let header = json!({"typ": "JWT", "alg": key.alg(), "jwk": key.jwk()});
        let proof = key.sign_raw(&header, &payload);
        assert!(verify_dpop_proof(&proof, "GET", htu, None, TEST_NOW, &cache)
            .unwrap_err()
            .contains("typ"));

        // Unsupported alg (HS256) even with a valid EC signature.
        let header = json!({"typ": "dpop+jwt", "alg": "HS256", "jwk": key.jwk()});
        let proof = key.sign_raw(&header, &payload);
        assert!(verify_dpop_proof(&proof, "GET", htu, None, TEST_NOW, &cache)
            .unwrap_err()
            .contains("alg"));

        // EdDSA proof carrying an EC jwk (cross-algorithm confusion).
        let ed = TestKey::ed25519();
        let header = json!({"typ": "dpop+jwt", "alg": "EdDSA", "jwk": key.jwk()});
        let payload = json!({"htm": "GET", "htu": htu, "iat": TEST_NOW, "jti": "x2"});
        let proof = ed.sign_raw(&header, &payload);
        assert!(verify_dpop_proof(&proof, "GET", htu, None, TEST_NOW, &cache).is_err());

        // Oversized jti.
        let header = json!({"typ": "dpop+jwt", "alg": key.alg(), "jwk": key.jwk()});
        let payload = json!({
            "htm": "GET", "htu": htu, "iat": TEST_NOW,
            "jti": "j".repeat(200),
        });
        let proof = key.sign_raw(&header, &payload);
        assert!(verify_dpop_proof(&proof, "GET", htu, None, TEST_NOW, &cache)
            .unwrap_err()
            .contains("jti"));
    }

    #[test]
    fn dpop_replay_cache_ttl_and_eviction() {
        let cache = DpopReplayCache::with_limits(120, 2);
        assert!(cache.check_and_insert("a", 1_000));
        assert!(!cache.check_and_insert("a", 1_000), "duplicate within TTL");
        assert!(cache.check_and_insert("b", 1_010));
        assert_eq!(cache.len(), 2);
        // Bounded size: inserting a third entry evicts the soonest-expiring one (a),
        // so a re-insertion is NOT a replay.
        assert!(cache.check_and_insert("c", 1_020));
        assert_eq!(cache.len(), 2);
        assert!(cache.check_and_insert("a", 1_025), "evicted jti may return");
        assert_eq!(cache.len(), 2);
        // TTL expiry: at t=1_150 all earlier entries (exp <= 1_145) are purged.
        assert!(cache.check_and_insert("b", 1_150));
        assert_eq!(cache.len(), 1);
        assert!(!cache.check_and_insert("b", 1_150), "fresh entry is now replayed");
    }

    #[test]
    fn pairing_code_format_normalize_and_hash() {
        for _ in 0..64 {
            let code = generate_pairing_code();
            assert_eq!(code.len(), 9, "XXXX-XXXX shape");
            assert_eq!(&code[4..5], "-");
            assert!(is_well_formed_pairing_code(&code), "generated code {code}");
        }
        // Crockford-style user input normalization: hyphens/spaces/O/I/L aliases.
        assert_eq!(normalize_pairing_code("abcd-wxyz"), "ABCDWXYZ");
        assert_eq!(normalize_pairing_code(" abcd wxyz "), "ABCDWXYZ");
        assert_eq!(normalize_pairing_code("AB0D-WXYZ"), "AB0DWXYZ");
        assert_eq!(normalize_pairing_code("abcd0wxy"), "ABCD0WXY");
        assert_eq!(normalize_pairing_code("oOIlLwxyz"), "00111WXYZ");
        // Normalized forms hash identically to the canonical code.
        assert_eq!(
            hash_pairing_code("ABCD-WXYZ"),
            hash_pairing_code("abcd wxyz")
        );
        assert_ne!(hash_pairing_code("ABCD-WXYZ"), hash_pairing_code("ABCD-WXYA"));
        // Malformed shapes are rejected before hitting the DB.
        assert!(!is_well_formed_pairing_code("ABC-WXYZ"));
        assert!(!is_well_formed_pairing_code("ABCDWXYZA"));
        assert!(!is_well_formed_pairing_code(""));
    }

    #[test]
    fn local_access_token_ephemeral_and_file_backed() {
        // Ephemeral tokens are never written to disk and stay constant per instance.
        let a = LocalAccessToken::ephemeral();
        let b = LocalAccessToken::ephemeral();
        assert_ne!(a.token(), b.token());
        assert!(a.path().is_none());
        assert!(a.matches(a.token()));
        assert!(!a.matches(b.token()));
        assert!(!a.matches("  "));

        // File-backed token round-trips and re-loads to the same value with 0600 perms.
        let dir = std::env::temp_dir().join(format!("teamd_lat_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("teamd.db");
        std::fs::write(&db_path, b"sqlite").unwrap();

        let first = LocalAccessToken::load_or_create(&db_path).unwrap();
        let token = first.token().to_string();
        assert!(token.len() >= 32);
        assert!(token.bytes().all(|b| b.is_ascii_alphanumeric()));
        assert_eq!(first.path(), Some(dir.join(LOCAL_ACCESS_TOKEN_FILE).as_path()));

        let reloaded = LocalAccessToken::load_or_create(&db_path).unwrap();
        assert_eq!(reloaded.token(), token, "token must persist across restarts");
        assert!(reloaded.matches(&token));

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(dir.join(LOCAL_ACCESS_TOKEN_FILE))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600, "token file must be chmod 0600");
        }

        // :memory: databases never touch the disk.
        let mem = LocalAccessToken::load_or_create(std::path::Path::new(":memory:")).unwrap();
        assert!(mem.path().is_none());
        assert!(!mem.matches(&token));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
