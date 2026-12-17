//! Complete pure-stdlib HTTP/1.1 + SSE server for `teamd`.
//!
//! Maintains 100% route, status-code, JSON payload, CORS, and SSE EventBus parity
//! with the Python reference server (`teamd/server.py`).

use crate::auth::{
    client_rate_key, dpop_ath, extract_cookie, generate_pairing_code, generate_random_hex,
    hash_pairing_code, is_https_request, is_well_formed_pairing_code, now_unix_sec,
    verify_dpop_proof, verify_dpop_proof_for_jkt, AuthConfig, DpopReplayCache, LocalAccessToken,
    LoginRateLimiter, CREDENTIAL_PREFIX, SESSION_COOKIE_NAME,
};
use crate::broker_client::{self, BrokerClient, BrokerError};
use crate::github_sync::{self, GitHubClient};
use crate::http_proto::{
    serve_sse_with_keepalive, EventBus, HttpParseError, HttpRequest, HttpResponse,
    DEFAULT_SSE_KEEPALIVE_SEC,
};
use crate::installer::{self, TargetOs};
use crate::mcp;
use crate::mcp_gateway;
use peers_relay::tunnel::{default_relay_key_path, HostUplinkHandle, HostUplinkStatus};
use rusqlite::{Connection, ErrorCode};
use serde_json::{json, Map, Value};
use std::collections::HashSet;
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;
use teamd_access_invariants as inv;
use teamd_core::db::{self, DbError};
use teamd_core::evidence::{self, EvidenceError};
use teamd_core::inflight;
use teamd_core::seed;
use teamd_core::state_machine::{self, LeaseWatchdog};

/// Embedded single-file web dashboard (`web/team.html`).
pub const EMBEDDED_TEAM_HTML: &str = include_str!("../../../web/team.html");

/// Runtime configuration for [`TeamServer`].
#[derive(Debug, Clone)]
pub struct ServerConfig {
    pub host: String,
    pub port: u16,
    pub db_path: PathBuf,
    pub seed: bool,
    pub evidence_dir: PathBuf,
    pub web_dir: Option<PathBuf>,
    pub github_token: Option<String>,
    pub broker_url: Option<String>,
    pub broker_token: Option<String>,
    pub watchdog_sec: u64,
    pub require_cross_device: bool,
    pub sse_keepalive_sec: u64,
    pub auth: AuthConfig,
    pub relay_url: Option<String>,
    pub relay_key_file: Option<PathBuf>,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            host: "127.0.0.1".to_string(),
            port: 8787,
            db_path: PathBuf::from("teamd.db"),
            seed: false,
            evidence_dir: PathBuf::from(".teamd-evidence"),
            web_dir: None,
            github_token: None,
            broker_url: None,
            broker_token: None,
            watchdog_sec: 15,
            require_cross_device: false,
            sse_keepalive_sec: DEFAULT_SSE_KEEPALIVE_SEC,
            auth: AuthConfig::default(),
            relay_url: None,
            relay_key_file: None,
        }
    }
}

pub(crate) struct ServerState {
    pub(crate) db: Mutex<Connection>,
    pub(crate) bus: EventBus,
    pub(crate) web_dir: Option<PathBuf>,
    pub(crate) evidence_dir: PathBuf,
    pub(crate) github_client: Option<GitHubClient>,
    pub(crate) broker_client: Option<BrokerClient>,
    pub(crate) require_cross_device: bool,
    pub(crate) sse_keepalive: Duration,
    pub(crate) auth: AuthConfig,
    pub(crate) rate_limiter: Arc<LoginRateLimiter>,
    pub(crate) relay_status: Option<HostUplinkStatus>,
    pub(crate) dpop_replay: DpopReplayCache,
    pub(crate) local_token: LocalAccessToken,
    /// Central MCP gateway master key (ChaCha20-Poly1305, BB-10).
    pub(crate) gateway_key: mcp_gateway::GatewayKey,
}

impl ServerState {
    pub(crate) fn publish(&self, reason: &str, extra: Option<Value>) {
        match extra {
            Some(Value::Object(map)) => self.bus.broadcast_with_extra(reason, Some(&map)),
            _ => self.bus.broadcast(reason),
        }
    }
}

/// Bound `teamd` HTTP/SSE server instance.
pub struct TeamServer {
    listener: TcpListener,
    addr: SocketAddr,
    state: Arc<ServerState>,
    stop: Arc<AtomicBool>,
    watchdog: Option<LeaseWatchdog>,
    relay_uplink: Option<HostUplinkHandle>,
}

/// Handle to a [`TeamServer`] running on a background thread.
pub struct ServerHandle {
    addr: SocketAddr,
    bus: EventBus,
    stop: Arc<AtomicBool>,
    watchdog: Option<LeaseWatchdog>,
    relay_uplink: Option<HostUplinkHandle>,
    thread: Option<JoinHandle<()>>,
}

impl ServerHandle {
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn bus(&self) -> &EventBus {
        &self.bus
    }

    /// Gracefully stop the accept loop, SSE streams, relay uplink, and lease watchdog.
    pub fn shutdown(mut self) {
        self.stop_inner();
    }

    fn stop_inner(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        self.bus.close();
        if let Some(up) = self.relay_uplink.take() {
            up.shutdown();
        }
        if let Some(wd) = self.watchdog.take() {
            wd.stop();
        }
        // Wake blocking `TcpListener::accept()` immediately.
        let _ = TcpStream::connect(self.addr);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for ServerHandle {
    fn drop(&mut self) {
        self.stop_inner();
    }
}

impl TeamServer {
    /// Initialize SQLite (and optional seed), bind TCP listener, and start lease watchdog if enabled.
    pub fn bind(config: ServerConfig) -> Result<Self, String> {
        let conn = db::connect(&config.db_path)
            .map_err(|e| format!("failed to open SQLite DB {}: {e}", config.db_path.display()))?;
        db::init_db(&conn).map_err(|e| format!("failed to initialize DB schema: {e}"))?;
        if config.seed {
            seed::seed_demo_data(&conn, false)
                .map_err(|e| format!("failed to seed demo data: {e}"))?;
        }

        let bind_addr = format!("{}:{}", config.host, config.port);
        let listener = TcpListener::bind(&bind_addr)
            .map_err(|e| format!("failed to bind {bind_addr}: {e}"))?;
        let addr = listener
            .local_addr()
            .map_err(|e| format!("failed to resolve local_addr: {e}"))?;

        let github_client = config
            .github_token
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|tok| GitHubClient::new(tok, "https://api.github.com", 15));

        let broker_client = config
            .broker_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|url| {
                let tok = config.broker_token.as_deref().unwrap_or("");
                BrokerClient::new(url, tok, 10)
            });

        let bus = EventBus::new();
        let watchdog = if config.watchdog_sec > 0 {
            let bus_cb = bus.clone();
            let wd = LeaseWatchdog::new(
                &config.db_path,
                Duration::from_secs(config.watchdog_sec),
                Some(Arc::new(move |events: &[Value]| {
                    let mut map = Map::new();
                    map.insert("events".to_string(), Value::Array(events.to_vec()));
                    bus_cb.broadcast_with_extra("lease_sweep", Some(&map));
                })),
                None,
            );
            wd.start();
            Some(wd)
        } else {
            None
        };

        let auth = config.auth.normalized();
        let local_token = LocalAccessToken::load_or_create(&config.db_path)
            .map_err(|e| format!("failed to provision local access token: {e}"))?;
        let gateway_key = mcp_gateway::GatewayKey::load_or_create(&config.db_path)
            .map_err(|e| format!("failed to provision MCP gateway master key: {e}"))?;
        if auth.mode.cloudflare_enabled() && auth.cf_team_domain.is_some() {
            let auth_warm = auth.clone();
            thread::spawn(move || {
                let _ = auth_warm.warm_up_cf_jwks();
            });
        }

        let relay_uplink = if let Some(ref raw_relay_url) = config.relay_url {
            let trimmed = raw_relay_url.trim();
            if trimmed.is_empty() {
                None
            } else {
                let key_path = config
                    .relay_key_file
                    .clone()
                    .unwrap_or_else(|| default_relay_key_path(&config.db_path));
                let local_target = if addr.ip().is_unspecified() {
                    SocketAddr::from(([127, 0, 0, 1], addr.port()))
                } else {
                    addr
                };
                Some(HostUplinkHandle::start(trimmed, Some(&key_path), local_target)?)
            }
        } else {
            None
        };
        let relay_status = relay_uplink.as_ref().map(HostUplinkHandle::status);

        let state = Arc::new(ServerState {
            db: Mutex::new(conn),
            bus,
            web_dir: config.web_dir,
            evidence_dir: config.evidence_dir,
            github_client,
            broker_client,
            require_cross_device: config.require_cross_device,
            sse_keepalive: Duration::from_secs(config.sse_keepalive_sec.max(1)),
            auth,
            rate_limiter: Arc::new(LoginRateLimiter::default()),
            relay_status,
            dpop_replay: DpopReplayCache::new(),
            local_token,
            gateway_key,
        });

        Ok(Self {
            listener,
            addr,
            state,
            stop: Arc::new(AtomicBool::new(false)),
            watchdog,
            relay_uplink,
        })
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn bus(&self) -> &EventBus {
        &self.state.bus
    }

    pub fn relay_status(&self) -> Option<HostUplinkStatus> {
        self.state.relay_status.clone()
    }

    /// Stop the server (useful when running `serve_forever` from another thread).
    pub fn shutdown(&self) {
        self.stop.store(true, Ordering::SeqCst);
        self.state.bus.close();
        if let Some(wd) = &self.watchdog {
            wd.stop();
        }
        let _ = TcpStream::connect(self.addr);
    }

    /// Run the blocking accept loop on the current thread until [`Self::shutdown`] is triggered.
    pub fn serve_forever(mut self) -> std::io::Result<()> {
        run_accept_loop(self.listener, self.state.clone(), self.stop.clone());
        self.state.bus.close();
        if let Some(up) = self.relay_uplink.take() {
            up.shutdown();
        }
        if let Some(wd) = self.watchdog.take() {
            wd.stop();
        }
        Ok(())
    }

    /// Spawn the accept loop on a background thread and return a [`ServerHandle`].
    pub fn serve_in_background(self) -> ServerHandle {
        let addr = self.addr;
        let bus = self.state.bus.clone();
        let stop = self.stop.clone();
        let watchdog = self.watchdog;
        let relay_uplink = self.relay_uplink;
        let listener = self.listener;
        let state = self.state;
        let stop_loop = stop.clone();

        let thread = thread::Builder::new()
            .name("teamd-http-accept".to_string())
            .spawn(move || {
                run_accept_loop(listener, state, stop_loop);
            })
            .expect("spawn teamd accept loop");

        ServerHandle {
            addr,
            bus,
            stop,
            watchdog,
            relay_uplink,
            thread: Some(thread),
        }
    }
}

fn run_accept_loop(listener: TcpListener, state: Arc<ServerState>, stop: Arc<AtomicBool>) {
    for incoming in listener.incoming() {
        if stop.load(Ordering::SeqCst) {
            break;
        }
        match incoming {
            Ok(stream) => {
                if stop.load(Ordering::SeqCst) {
                    break;
                }
                let st = state.clone();
                let _ = thread::spawn(move || {
                    handle_connection(stream, &st);
                });
            }
            Err(_) => {
                if stop.load(Ordering::SeqCst) {
                    break;
                }
            }
        }
    }
}

fn is_auth_exempt(method: &str, path: &str) -> bool {
    if method == "OPTIONS" {
        return true;
    }
    match (method, path) {
        ("GET", "/health" | "/" | "/team.html" | "/web/team.html") => true,
        ("GET", "/api/auth/me") => true,
        ("GET", "/api/access/session") => true,
        ("POST", "/api/access/exchange") => true,
        ("POST", "/api/auth/login" | "/api/auth/logout") => true,
        ("POST", "/heartbeat" | "/evidence") => true,
        ("POST" | "GET" | "DELETE", "/mcp") => true,
        ("POST", "/api/devices/enroll") => true,
        ("GET", "/api/devices/installer" | "/api/devices/uninstaller") => true,
        _ => false,
    }
}

fn unauthorized_response(auth: &AuthConfig) -> HttpResponse {
    HttpResponse::json(
        401,
        json!({
            "error": "unauthorized",
            "auth_mode": auth.mode.as_str(),
            "password_enabled": auth.mode.password_enabled(),
            "cloudflare_enabled": auth.mode.cloudflare_enabled(),
        }),
    )
}

// ---------------------------------------------------------------------------
// QR one-time pairing, RFC 9449 DPoP credentials & access policy (BB-02/BB-03)
// ---------------------------------------------------------------------------

/// Credential id reported for loopback local-token callers (not a DB row).
const LOCAL_TOKEN_CRED_ID: &str = "local-access-token";

/// Resolved caller identity for a single incoming HTTP request.
#[derive(Debug, Clone)]
enum RequestAccess {
    /// No verifiable owner or machine identity.
    Anonymous,
    /// Paired owner credential: browser session cookie, DPoP-bound CLI token,
    /// or the loopback `local-access-token`.
    OwnerCredential {
        cred_id: String,
        kind: &'static str,
        via: &'static str,
    },
    /// Verified human owner session (password login or Cloudflare Access JWT).
    OwnerSession {
        user: String,
        provider: String,
    },
    /// Machine caller holding an active `devices.token_hash` Bearer token.
    Machine {
        host_id: String,
    },
}

impl RequestAccess {
    /// Whether the caller is an authenticated human owner.
    fn is_owner(&self) -> bool {
        matches!(
            self,
            RequestAccess::OwnerCredential { .. } | RequestAccess::OwnerSession { .. }
        )
    }

    /// `teamd_access_invariants` caller kind, used at every authorization decision.
    fn caller_kind(&self) -> u8 {
        match self {
            RequestAccess::Anonymous => inv::CALLER_ANONYMOUS,
            RequestAccess::OwnerCredential { .. } => inv::CALLER_OWNER_CREDENTIAL,
            RequestAccess::OwnerSession { .. } => inv::CALLER_OWNER_SESSION,
            RequestAccess::Machine { .. } => inv::CALLER_MACHINE,
        }
    }

    fn credential_id(&self) -> Option<&str> {
        match self {
            RequestAccess::OwnerCredential { cred_id, .. } => Some(cred_id),
            _ => None,
        }
    }

    fn via(&self) -> &str {
        match self {
            RequestAccess::Anonymous => "anonymous",
            RequestAccess::OwnerCredential { via, .. } => via,
            RequestAccess::OwnerSession { provider, .. } => provider,
            RequestAccess::Machine { .. } => "machine",
        }
    }

    fn user(&self) -> Option<&str> {
        match self {
            RequestAccess::OwnerSession { user, .. } => Some(user),
            _ => None,
        }
    }

    /// Whether this caller is bound to a device or a DPoP key.
    fn device_bound(&self) -> bool {
        match self {
            RequestAccess::Machine { .. } => true,
            RequestAccess::OwnerCredential { kind, .. } => *kind == "cli_dpop",
            _ => false,
        }
    }
}

/// Whether the request carries a machine device token (Bearer or `X-Device-Token`).
fn has_device_token_header(req: &HttpRequest) -> bool {
    req.bearer_token().is_some()
        || req
            .header("x-device-token")
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .is_some()
}

/// Resolve a presented credential secret (`cred.<hex>` cookie or Bearer) to an owner identity.
///
/// Every decision runs through the Anneal-verified kernel (`can_use_credential`):
/// revoked/expired credentials are rejected monotonic; DPoP-bound credentials
/// additionally require a valid per-request proof bound to `htm`/`htu`/`ath`/`jkt`.
fn resolve_credential_token(
    req: &HttpRequest,
    state: &ServerState,
    raw_secret: &str,
) -> Option<RequestAccess> {
    let raw_secret = raw_secret.trim();
    if raw_secret.len() > 160 {
        return None;
    }
    let secret_hash = db::hash_token(raw_secret);
    let row = {
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        db::lookup_access_credential_by_secret_hash(&conn, &secret_hash)
            .ok()
            .flatten()
    }?;
    let cred_state = if row.get("revoked_at").map(Value::is_null).unwrap_or(false) {
        inv::CRED_ACTIVE
    } else {
        inv::CRED_REVOKED
    };
    let now_ms = db::now_ms();
    let is_expired = row
        .get("expires_at")
        .and_then(Value::as_i64)
        .map(|exp| exp <= now_ms)
        .unwrap_or(false);
    let jkt = row
        .get("dpop_jkt")
        .and_then(Value::as_str)
        .map(str::to_string);
    let requires_dpop = jkt.is_some();
    let dpop_verified = if requires_dpop {
        let htu = format!("{}{}", derive_teamd_url(req, None), req.path);
        let expected_ath = dpop_ath(raw_secret);
        verify_dpop_proof_for_jkt(
            req.header("dpop").unwrap_or(""),
            &req.method,
            &htu,
            Some(&expected_ath),
            jkt.as_deref(),
            now_unix_sec(),
            &state.dpop_replay,
        )
        .is_ok()
    } else {
        false
    };
    if !inv::can_use_credential(cred_state, is_expired, requires_dpop, dpop_verified) {
        return None;
    }
    let cred_id = row.get("cred_id").and_then(Value::as_str)?.to_string();
    let kind: &'static str = match row.get("kind").and_then(Value::as_str) {
        Some("cli_dpop") => "cli_dpop",
        _ => "browser_session",
    };
    let via: &'static str = if kind == "cli_dpop" { "dpop" } else { "browser_session" };
    // Best-effort `last_used_at` touch (never blocks the request).
    {
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        let _ = db::touch_access_credential(&conn, &cred_id, now_ms);
    }
    Some(RequestAccess::OwnerCredential {
        cred_id,
        kind,
        via,
    })
}

/// Resolve the effective caller identity of a request, strongest signal first.
fn resolve_access(req: &HttpRequest, state: &ServerState, _peer_ip: &str) -> RequestAccess {
    // 1. Owner credential presented as a Bearer token (`cred.<hex>`).
    if let Some(token) = req.bearer_token() {
        if token.starts_with(CREDENTIAL_PREFIX) {
            if let Some(access) = resolve_credential_token(req, state, token) {
                return access;
            }
        } else if state.local_token.matches(token) {
            return RequestAccess::OwnerCredential {
                cred_id: LOCAL_TOKEN_CRED_ID.to_string(),
                kind: "local_token",
                via: "local_token",
            };
        }
    }
    // 2. Owner credential carried by the `teamd_session` cookie (`cred.<hex>`).
    if let Some(cookie_val) = req
        .header("cookie")
        .and_then(|c| extract_cookie(Some(c), SESSION_COOKIE_NAME))
        .filter(|v| v.starts_with(CREDENTIAL_PREFIX))
    {
        if let Some(access) = resolve_credential_token(req, state, cookie_val) {
            return access;
        }
    }
    // 3. Human owner session (password cookie / Cloudflare Access JWT). Skipped in
    //    open (`none`) mode, where `authenticate_human` would authenticate everyone.
    if state.auth.mode.is_enabled() {
        if let Some(id) = state.auth.authenticate_human(req) {
            return RequestAccess::OwnerSession {
                user: id.user,
                provider: id.provider.to_string(),
            };
        }
    }
    // 4. Machine device token (`devices.token_hash`, Bearer or `X-Device-Token`).
    if let Some(raw_tok) = req
        .bearer_token()
        .or_else(|| req.header("x-device-token").map(str::trim).filter(|s| !s.is_empty()))
    {
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        if let Ok(Some(dev)) = evidence::authenticate_device_token(&conn, raw_tok) {
            if let Some(host_id) = dev.get("host_id").and_then(Value::as_str) {
                return RequestAccess::Machine {
                    host_id: host_id.to_string(),
                };
            }
        }
    }
    RequestAccess::Anonymous
}

fn machine_forbidden_response(action: &str) -> HttpResponse {
    HttpResponse::json(
        403,
        json!({
            "code": "machine_access_management_forbidden",
            "error": format!("Machine device tokens cannot {action}."),
        }),
    )
}

fn require_sign_in_response(conn: &Connection) -> bool {
    db::get_require_sign_in(conn).unwrap_or(false)
}

fn current_require_sign_in(state: &ServerState) -> bool {
    let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
    require_sign_in_response(&conn)
}

/// Route dispatcher for `/api/access/*` and `/api/auth/me` (BB-02/BB-03).
/// Returns `None` when the path is not an access route (falls through to 404/405).
fn handle_access_route(
    req: &HttpRequest,
    state: &ServerState,
    peer_ip: &str,
    access: &RequestAccess,
    effective_required: bool,
) -> Option<HttpResponse> {
    let parts = path_segments(&req.path);
    if parts.first() != Some(&"api") || parts.get(1) != Some(&"access") {
        if req.method == "GET" && req.path == "/api/auth/me" {
            return Some(handle_auth_me(state, access));
        }
        return None;
    }
    let sub = parts.get(2).copied();
    match (req.method.as_str(), sub) {
        ("GET", Some("session")) => Some(handle_access_session(state, access)),
        ("POST", Some("pair")) => Some(handle_access_pair(
            req,
            state,
            access,
            effective_required,
        )),
        ("POST", Some("exchange")) => Some(handle_access_exchange(req, state, peer_ip)),
        ("GET", Some("credentials")) if parts.len() == 3 => {
            Some(handle_access_list_credentials(state, access))
        }
        ("DELETE", Some("credentials")) if parts.len() == 4 => {
            Some(handle_access_revoke(req, state, access, parts[3]))
        }
        ("PUT", Some("require-sign-in")) => Some(handle_access_require_sign_in(
            req,
            state,
            access,
            effective_required,
        )),
        _ => None,
    }
}

/// `GET /api/auth/me` — legacy shape plus `require_sign_in` and `credential_id`,
/// now honoring paired browser/DPoP/local-token credentials.
fn handle_auth_me(state: &ServerState, access: &RequestAccess) -> HttpResponse {
    let require_sign_in = current_require_sign_in(state);
    let auth_mode = state.auth.mode.as_str();
    let mut payload = json!({
        "auth_mode": auth_mode,
        "password_enabled": state.auth.mode.password_enabled(),
        "cloudflare_enabled": state.auth.mode.cloudflare_enabled(),
        "require_sign_in": require_sign_in,
        "credential_id": access.credential_id(),
        "via": access.via(),
    });
    match access {
        RequestAccess::OwnerCredential { .. } => {
            payload["authenticated"] = json!(true);
            payload["user"] = Value::Null;
            payload["provider"] = Value::Null;
        }
        RequestAccess::OwnerSession { user, provider } => {
            payload["authenticated"] = json!(true);
            payload["user"] = json!(user);
            payload["provider"] = json!(provider);
        }
        RequestAccess::Machine { host_id } => {
            payload["authenticated"] = json!(false);
            payload["user"] = json!(host_id);
            payload["provider"] = json!("machine");
        }
        RequestAccess::Anonymous => {
            // Open (`none`) mode without `require_sign_in` keeps the legacy
            // "authenticated local user" semantics for backward compatibility.
            let open_local = !state.auth.mode.is_enabled() && !require_sign_in;
            payload["authenticated"] = json!(open_local);
            payload["user"] = if open_local { json!("local") } else { Value::Null };
            payload["provider"] = if open_local { json!("none") } else { Value::Null };
        }
    }
    HttpResponse::json(200, payload)
}

/// `GET /api/access/session`
fn handle_access_session(state: &ServerState, access: &RequestAccess) -> HttpResponse {
    let require_sign_in = current_require_sign_in(state);
    HttpResponse::json(
        200,
        json!({
            "authenticated": access.is_owner(),
            "via": if access.is_owner() { json!(access.via()) } else { Value::Null },
            "credential_id": access.credential_id(),
            "user": access.user(),
            "require_sign_in": require_sign_in,
            "auth_mode": state.auth.mode.as_str(),
            "password_enabled": state.auth.mode.password_enabled(),
            "cloudflare_enabled": state.auth.mode.cloudflare_enabled(),
            "device_bound": access.device_bound(),
        }),
    )
}

/// `POST /api/access/pair` — issue a single-use, 10-minute pairing code.
fn handle_access_pair(
    req: &HttpRequest,
    state: &ServerState,
    access: &RequestAccess,
    effective_required: bool,
) -> HttpResponse {
    // Kernel: machines can never manage access.
    if matches!(access, RequestAccess::Machine { .. }) {
        return machine_forbidden_response("issue pairing codes");
    }
    if effective_required && !inv::can_manage_access(access.caller_kind()) {
        return HttpResponse::json(
            401,
            json!({"error": "Sign in or pair this device before issuing pairing codes."}),
        );
    }
    let body = match parse_json_object(req) {
        Ok(b) => b,
        Err(resp) => return resp,
    };
    let label = body
        .get("label")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    let ttl_sec = body.get("ttl_sec").and_then(Value::as_i64).unwrap_or(600);
    let code = generate_pairing_code();
    let code_hash = hash_pairing_code(&code);
    let created_by = access.credential_id().map(str::to_string);
    let created = {
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        match db::create_pairing_code(
            &conn,
            &code_hash,
            created_by.as_deref(),
            label,
            ttl_sec,
        ) {
            Ok(v) => v,
            Err(e) => return db_err_response(e),
        }
    };
    HttpResponse::json(
        201,
        json!({
            "code": code,
            "expires_at": created.get("expires_at").cloned().unwrap_or(Value::Null),
            "ttl_sec": created.get("ttl_sec").cloned().unwrap_or(json!(600)),
            "pair_fragment": format!("#pair={code}"),
        }),
    )
}

/// `POST /api/access/exchange` — consume a pairing code into a credential.
///
/// Rate-limited (5 failures / 60s per client key), atomically single-use, and
/// `mode: "dpop"` requires a valid RFC 9449 proof for THIS request.
fn handle_access_exchange(
    req: &HttpRequest,
    state: &ServerState,
    peer_ip: &str,
) -> HttpResponse {
    let body = match parse_json_object(req) {
        Ok(b) => b,
        Err(resp) => return resp,
    };
    let rate_key = client_rate_key(req, peer_ip);
    if state.rate_limiter.is_limited(&rate_key) {
        return HttpResponse::json(
            429,
            json!({"error": "Too many failed pairing attempts. Try again later."}),
        );
    }
    let invalid_code = || {
        state.rate_limiter.record_failure(&rate_key);
        HttpResponse::json(
            401,
            json!({
                "code": "invalid_or_expired_code",
                "error": "Invalid or expired pairing code.",
            }),
        )
    };
    let code = body
        .get("code")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    if !is_well_formed_pairing_code(code) {
        return invalid_code();
    }
    let label = body
        .get("label")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    let mode = body
        .get("mode")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_ascii_lowercase())
        .unwrap_or_else(|| "browser".to_string());
    if mode != "browser" && mode != "dpop" {
        return HttpResponse::json(
            400,
            json!({"error": "mode must be \"browser\" or \"dpop\"."}),
        );
    }
    // DPoP mode: verify the proof BEFORE consuming the code so an unproven
    // caller can never burn a valid pairing code.
    let verified = if mode == "dpop" {
        let Some(proof) = req.header("dpop").filter(|s| !s.trim().is_empty()) else {
            state.rate_limiter.record_failure(&rate_key);
            return HttpResponse::json(
                401,
                json!({
                    "code": "invalid_dpop_proof",
                    "error": "mode \"dpop\" requires a DPoP proof header.",
                }),
            );
        };
        let htu = format!("{}{}", derive_teamd_url(req, None), req.path);
        match verify_dpop_proof(
            proof,
            "POST",
            &htu,
            None,
            now_unix_sec(),
            &state.dpop_replay,
        ) {
            Ok(v) => Some(v),
            Err(err) => {
                state.rate_limiter.record_failure(&rate_key);
                return HttpResponse::json(
                    401,
                    json!({"code": "invalid_dpop_proof", "error": err}),
                );
            }
        }
    } else {
        None
    };

    // Kernel-gated atomic single-use consumption.
    let code_hash = hash_pairing_code(code);
    let now_ms = db::now_ms();
    let consumed = {
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        match db::get_pairing_code(&conn, &code_hash) {
            Ok(Some(row)) => {
                let pair_state = if !row.get("revoked_at").map(Value::is_null).unwrap_or(false) {
                    inv::PAIR_REVOKED
                } else if !row.get("consumed_at").map(Value::is_null).unwrap_or(false) {
                    inv::PAIR_CONSUMED
                } else {
                    inv::PAIR_ISSUED
                };
                let expired = row
                    .get("expires_at")
                    .and_then(Value::as_i64)
                    .map(|exp| exp <= now_ms)
                    .unwrap_or(true);
                if !inv::can_consume_pairing_code(pair_state, expired) {
                    None
                } else {
                    db::consume_pairing_code(&conn, &code_hash, now_ms)
                        .ok()
                        .flatten()
                }
            }
            _ => None,
        }
    };
    let Some(pair_row) = consumed else {
        return invalid_code();
    };
    let label_final = if label.is_empty() {
        pair_row
            .get("label_hint")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    } else {
        label.to_string()
    };

    // Issue the credential (only the SHA-256 hash of the secret is persisted).
    let cred_id = format!("cred-{}", generate_random_hex(8));
    let kind = if mode == "dpop" { "cli_dpop" } else { "browser_session" };
    let secret = format!("{CREDENTIAL_PREFIX}{}", generate_random_hex(32));
    let secret_hash = db::hash_token(&secret);
    let dpop_jkt = verified.as_ref().map(|v| v.jkt.clone());
    let secure_only = is_https_request(req);
    let inserted = {
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        db::insert_access_credential(
            &conn,
            &cred_id,
            kind,
            &label_final,
            peer_ip,
            &secret_hash,
            dpop_jkt.as_deref(),
            secure_only,
            None,
        )
    };
    if let Err(e) = inserted {
        return db_err_response(e);
    }
    state.publish(
        "access_credential_created",
        Some(json!({"credential_id": cred_id, "kind": kind})),
    );
    if mode == "browser" {
        let cookie = format!(
            "{SESSION_COOKIE_NAME}={secret}; Path=/; HttpOnly; SameSite=Lax{}",
            if secure_only { "; Secure" } else { "" }
        );
        return HttpResponse::json(
            200,
            json!({
                "authenticated": true,
                "credential_id": cred_id,
                "kind": kind,
                "label": label_final,
            }),
        )
        .with_header("Set-Cookie", cookie);
    }
    HttpResponse::json(
        200,
        json!({
            "authenticated": true,
            "credential_id": cred_id,
            "kind": kind,
            "label": label_final,
            "token_type": "DPoP",
            "access_token": secret,
            "jkt": dpop_jkt,
        }),
    )
}

/// `GET /api/access/credentials`
fn handle_access_list_credentials(state: &ServerState, access: &RequestAccess) -> HttpResponse {
    if matches!(access, RequestAccess::Machine { .. }) {
        return machine_forbidden_response("list access credentials");
    }
    let require_sign_in = current_require_sign_in(state);
    let creds = {
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        db::list_access_credentials(&conn)
    };
    let creds = match creds {
        Ok(rows) => rows,
        Err(e) => return db_err_response(e),
    };
    let current_cred = access.credential_id();
    let credentials: Vec<Value> = creds
        .into_iter()
        .map(|c| {
            let mut item = c;
            let dpop_bound = !item.get("dpop_jkt").map(Value::is_null).unwrap_or(true);
            let cred_id = item
                .get("cred_id")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let is_current = current_cred == Some(cred_id.as_str());
            item.as_object_mut().map(|obj| {
                obj.insert("device_bound".into(), json!(dpop_bound));
                obj.insert("current".into(), json!(is_current));
                // Never expose secret material (already absent from the row).
                obj.remove("secret_hash");
            });
            item
        })
        .collect();
    HttpResponse::json(
        200,
        json!({"credentials": credentials, "require_sign_in": require_sign_in}),
    )
}

/// `DELETE /api/access/credentials/{id}`
fn handle_access_revoke(
    req: &HttpRequest,
    state: &ServerState,
    access: &RequestAccess,
    cred_id: &str,
) -> HttpResponse {
    if matches!(access, RequestAccess::Machine { .. }) {
        return machine_forbidden_response("revoke access credentials");
    }
    // Kernel: only authenticated human owners may manage access credentials.
    if !inv::can_manage_access(access.caller_kind()) {
        return HttpResponse::json(
            401,
            json!({"error": "Sign in or pair this device before revoking credentials."}),
        );
    }
    let now_ms = db::now_ms();
    let revoked = {
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        db::revoke_access_credential(&conn, cred_id, now_ms)
    };
    match revoked {
        Ok(true) => {
            state.publish(
                "access_credential_revoked",
                Some(json!({"credential_id": cred_id})),
            );
            let mut resp =
                HttpResponse::json(200, json!({"revoked": true, "cred_id": cred_id}));
            // Revoking the caller's own browser session also clears its cookie.
            if let RequestAccess::OwnerCredential {
                cred_id: current,
                via,
                ..
            } = access
            {
                if *via == "browser_session" && current == &cred_id {
                    resp = resp.with_header(
                        "Set-Cookie",
                        AuthConfig::clear_session_cookie(is_https_request(req)),
                    );
                }
            }
            resp
        }
        Ok(false) => HttpResponse::json(
            404,
            json!({"error": format!("Credential not found or already revoked: {cred_id}")}),
        ),
        Err(e) => db_err_response(e),
    }
}

/// `PUT /api/access/require-sign-in` — self-lockout-guarded access policy toggle.
fn handle_access_require_sign_in(
    req: &HttpRequest,
    state: &ServerState,
    access: &RequestAccess,
    effective_required: bool,
) -> HttpResponse {
    let body = match parse_json_object(req) {
        Ok(b) => b,
        Err(resp) => return resp,
    };
    let Some(enabled) = body.get("enabled").and_then(Value::as_bool) else {
        return HttpResponse::json(
            400,
            json!({"error": "Body must include boolean `enabled`."}),
        );
    };
    // Kernel: machines can never manage the access policy.
    if matches!(access, RequestAccess::Machine { .. }) {
        return machine_forbidden_response("change the require-sign-in policy");
    }
    // Kernel (self-lockout guard): only authenticated human owners may ENABLE
    // require_sign_in — an anonymous or machine caller must sign in first.
    if enabled && !inv::can_enable_require_sign_in(access.caller_kind()) {
        return HttpResponse::json(
            409,
            json!({
                "code": "sign_in_this_device_first",
                "error": "Sign in this device before requiring sign-in.",
            }),
        );
    }
    if !enabled && effective_required && !inv::can_manage_access(access.caller_kind()) {
        return unauthorized_response(&state.auth);
    }
    let persisted = {
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        db::set_require_sign_in(&conn, enabled)
    };
    if let Err(e) = persisted {
        return db_err_response(e);
    }
    state.publish(
        "access_require_sign_in",
        Some(json!({"require_sign_in": enabled})),
    );
    HttpResponse::json(200, json!({"require_sign_in": enabled}))
}

// ---------------------------------------------------------------------------
// Central MCP Gateway registry routes (BB-10) — owner-only management
// ---------------------------------------------------------------------------

/// Route dispatcher for `/api/mcp-gateway/*`.
///
/// Owner-only: machine device tokens are strictly rejected with
/// `403 machine_access_management_forbidden` (Anneal-verified kernel), and
/// when sign-in is effectively required the caller must be a human owner.
/// Returns `None` when the path is not an MCP gateway route.
fn handle_mcp_gateway_route(
    req: &HttpRequest,
    state: &ServerState,
    access: &RequestAccess,
    effective_required: bool,
) -> Option<HttpResponse> {
    let parts = path_segments(&req.path);
    if parts.first() != Some(&"api") || parts.get(1) != Some(&"mcp-gateway") {
        return None;
    }
    // Kernel: machines can never manage the gateway registry (secrets live here).
    if matches!(access, RequestAccess::Machine { .. }) {
        return Some(machine_forbidden_response(
            "manage MCP gateway connections or ACL rules",
        ));
    }
    if effective_required && !inv::can_manage_access(access.caller_kind()) {
        return Some(HttpResponse::json(
            401,
            json!({"error": "Sign in or pair this device before managing MCP gateway connections."}),
        ));
    }
    let sub = parts.get(2).copied();
    match (req.method.as_str(), sub) {
        ("GET", Some("connections")) if parts.len() == 3 => {
            Some(handle_mcp_gateway_list(state))
        }
        ("POST", Some("connections")) if parts.len() == 3 => {
            Some(handle_mcp_gateway_upsert_connection(req, state))
        }
        ("DELETE", Some("connections")) if parts.len() == 4 => {
            Some(handle_mcp_gateway_delete_connection(state, parts[3]))
        }
        ("POST", Some("acl")) if parts.len() == 3 => {
            Some(handle_mcp_gateway_upsert_acl(req, state))
        }
        ("DELETE", Some("acl")) if parts.len() == 4 => {
            Some(handle_mcp_gateway_delete_acl(state, parts[3]))
        }
        _ => Some(HttpResponse::json(
            404,
            json!({"error": format!("Not found: {}", req.path)}),
        )),
    }
}

/// `GET /api/mcp-gateway/connections` — full registry snapshot WITHOUT secrets.
fn handle_mcp_gateway_list(state: &ServerState) -> HttpResponse {
    let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
    let connections = db::list_mcp_connections(&conn);
    let acl_rules = db::list_mcp_acl_rules(&conn, None);
    match (connections, acl_rules) {
        (Ok(conns), Ok(rules)) => {
            HttpResponse::json(200, json!({"connections": conns, "acl_rules": rules}))
        }
        (Err(e), _) | (_, Err(e)) => db_err_response(e),
    }
}

/// `POST /api/mcp-gateway/connections` — upsert a connection, encrypting the
/// optional `secret` with the gateway master key (AAD = resolved conn_id).
fn handle_mcp_gateway_upsert_connection(req: &HttpRequest, state: &ServerState) -> HttpResponse {
    let body = match parse_json_object(req) {
        Ok(b) => b,
        Err(resp) => return resp,
    };
    let name = body
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("")
        .to_string();
    if name.is_empty() {
        return HttpResponse::json(400, json!({"error": "name is required."}));
    }
    let raw_url = body
        .get("endpoint_url")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    let endpoint_url = match mcp_gateway::validate_upstream_mcp_url(&raw_url) {
        Ok(url) => url,
        Err(e) => return HttpResponse::json(400, json!({"error": e})),
    };
    let secret = body
        .get("secret")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let auth_kind = match body
        .get("auth_kind")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(k) => k.to_string(),
        // Providing a secret without auth_kind implies bearer auth.
        None if secret.is_some() => "bearer".to_string(),
        None => "none".to_string(),
    };
    let conn_id_in = body
        .get("conn_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());

    // Resolve the target row FIRST so the encryption AAD always matches the
    // stored conn_id (prevents cross-row ciphertext confusion on renames).
    let existing_id = {
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        match db::find_mcp_connection_id(&conn, conn_id_in, &name) {
            Ok(v) => v,
            Err(e) => return db_err_response(e),
        }
    };
    let conn_id = existing_id.unwrap_or_else(|| db::new_id("MCPC-"));

    let mut data = json!({
        "conn_id": conn_id,
        "name": name,
        "endpoint_url": endpoint_url,
        "auth_kind": auth_kind,
    });
    if let Some(v) = body.get("transport") {
        data["transport"] = v.clone();
    }
    if let Some(v) = body.get("enabled") {
        data["enabled"] = v.clone();
    }
    if let Some(secret) = secret {
        let (ciphertext, nonce) =
            match state.gateway_key.encrypt_secret(&secret, &conn_id) {
                Ok(pair) => pair,
                Err(e) => {
                    return HttpResponse::json(
                        500,
                        json!({"error": format!("failed to encrypt gateway secret: {e}")}),
                    )
                }
            };
        data["secret_ciphertext"] = json!(ciphertext);
        data["secret_nonce"] = json!(nonce);
    } else if matches!(body.get("clear_secret"), Some(Value::Bool(true))) {
        data["clear_secret"] = json!(true);
    }

    let created = {
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        db::upsert_mcp_connection(&conn, &data)
    };
    match created {
        Ok(connection) => {
            state.publish(
                "mcp_connection_upserted",
                Some(json!({
                    "conn_id": connection.get("conn_id").cloned().unwrap_or(Value::Null),
                    "name": connection.get("name").cloned().unwrap_or(Value::Null),
                })),
            );
            HttpResponse::json(201, json!({"connection": connection}))
        }
        Err(e) => db_err_response(e),
    }
}

/// `DELETE /api/mcp-gateway/connections/{conn_id}` — removes the connection
/// and all of its ACL rules.
fn handle_mcp_gateway_delete_connection(state: &ServerState, conn_id: &str) -> HttpResponse {
    let conn_id = conn_id.trim();
    if conn_id.is_empty() {
        return HttpResponse::json(400, json!({"error": "conn_id is required."}));
    }
    let result = {
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        db::delete_mcp_connection(&conn, conn_id)
    };
    match result {
        Ok(payload) => {
            state.publish(
                "mcp_connection_deleted",
                Some(json!({"conn_id": conn_id})),
            );
            HttpResponse::json(200, payload)
        }
        Err(e) => db_err_response(e),
    }
}

/// `POST /api/mcp-gateway/acl` — creates or updates a 3-tier ACL rule.
fn handle_mcp_gateway_upsert_acl(req: &HttpRequest, state: &ServerState) -> HttpResponse {
    let body = match parse_json_object(req) {
        Ok(b) => b,
        Err(resp) => return resp,
    };
    let created = {
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        db::upsert_mcp_acl_rule(&conn, &body)
    };
    match created {
        Ok(rule) => {
            state.publish(
                "mcp_acl_rule_upserted",
                Some(json!({
                    "rule_id": rule.get("rule_id").cloned().unwrap_or(Value::Null),
                    "conn_id": rule.get("conn_id").cloned().unwrap_or(Value::Null),
                })),
            );
            HttpResponse::json(201, json!({"rule": rule}))
        }
        Err(e) => db_err_response(e),
    }
}

/// `DELETE /api/mcp-gateway/acl/{rule_id}` — removes one ACL rule.
fn handle_mcp_gateway_delete_acl(state: &ServerState, rule_id: &str) -> HttpResponse {
    let rule_id = rule_id.trim();
    if rule_id.is_empty() {
        return HttpResponse::json(400, json!({"error": "rule_id is required."}));
    }
    let result = {
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        db::delete_mcp_acl_rule(&conn, rule_id)
    };
    match result {
        Ok(payload) => {
            state.publish("mcp_acl_rule_deleted", Some(json!({"rule_id": rule_id})));
            HttpResponse::json(200, payload)
        }
        Err(e) => db_err_response(e),
    }
}

fn handle_connection(mut stream: TcpStream, state: &ServerState) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(30)));
    let peer_ip = stream
        .peer_addr()
        .map(|a| a.ip().to_string())
        .unwrap_or_else(|_| "unknown".to_string());

    let req = match HttpRequest::parse(&mut stream) {
        Ok(r) => r,
        Err(HttpParseError::EmptyRequest) => return,
        Err(HttpParseError::BodyTooLarge(n)) => {
            let _ = HttpResponse::json(
                413,
                json!({"error": format!("Request body too large: {n} bytes")}),
            )
            .write_to(&mut stream);
            return;
        }
        Err(HttpParseError::UnsupportedMethod(m)) => {
            let _ = HttpResponse::json(405, json!({"error": format!("Method not allowed: {m}")}))
                .write_to(&mut stream);
            return;
        }
        Err(e) => {
            let _ = HttpResponse::json(400, json!({"error": e.to_string()})).write_to(&mut stream);
            return;
        }
    };

    let require_sign_in = {
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        db::get_require_sign_in(&conn).unwrap_or(false)
    };
    let effective_required = state.auth.mode.is_enabled() || require_sign_in;
    let access = resolve_access(&req, state, &peer_ip);

    if effective_required && !is_auth_exempt(&req.method, &req.path) {
        // Machine callers reaching `/api/access/*` or the MCP gateway registry
        // get an explicit 403 from the handler instead of the generic 401.
        let machine_on_access_route = matches!(access, RequestAccess::Machine { .. })
            && (req.path.starts_with("/api/access/")
                || req.path.starts_with("/api/mcp-gateway/"));
        if !access.is_owner() && !machine_on_access_route {
            let _ = unauthorized_response(&state.auth).write_to(&mut stream);
            return;
        }
    }
    // `/mcp` is exempt from the human gate (device tokens) but must not become an anonymous
    // backdoor once `require_sign_in` is on without a configured auth mode.
    if require_sign_in
        && !state.auth.mode.is_enabled()
        && req.path == "/mcp"
        && matches!(access, RequestAccess::Anonymous)
        && !has_device_token_header(&req)
    {
        let _ = unauthorized_response(&state.auth).write_to(&mut stream);
        return;
    }

    if req.method == "GET" && req.path == "/api/team/stream" {
        // SSE connections are long-lived; clear read/write timeouts.
        let _ = stream.set_read_timeout(None);
        let _ = stream.set_write_timeout(Some(Duration::from_secs(60)));
        serve_sse_with_keepalive(&mut stream, &state.bus, state.sse_keepalive);
        return;
    }

    let resp = dispatch_request(&req, state, &peer_ip, &access, effective_required);
    let _ = resp.write_to(&mut stream);
}

fn db_err_response(err: DbError) -> HttpResponse {
    let status = match &err {
        DbError::NotFound(_) => 404,
        DbError::Validation(_) => 400,
        DbError::Conflict(_) => 409,
        DbError::Sqlite(rusqlite::Error::SqliteFailure(f, _))
            if f.code == ErrorCode::ConstraintViolation =>
        {
            400
        }
        DbError::Sqlite(_) => 500,
    };
    HttpResponse::json(status, json!({"error": err.to_string()}))
}

fn evidence_err_response(err: EvidenceError) -> HttpResponse {
    HttpResponse::json(err.status_code(), json!({"error": err.to_string()}))
}

fn broker_err_response(err: BrokerError) -> HttpResponse {
    let status = err.status_code.unwrap_or_else(|| {
        if err.message.contains("not found") || err.message.contains("Not found") {
            404
        } else {
            400
        }
    });
    HttpResponse::json(status, json!({"error": err.message}))
}

fn derive_teamd_url(req: &HttpRequest, explicit: Option<&str>) -> String {
    if let Some(raw) = explicit.map(str::trim).filter(|s| !s.is_empty()) {
        return raw.trim_end_matches('/').to_string();
    }
    if let Some(host) = req.header("host").map(str::trim).filter(|s| !s.is_empty()) {
        let proto = req
            .header("x-forwarded-proto")
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("http");
        return format!("{proto}://{}", host.trim_end_matches('/'));
    }
    "http://127.0.0.1:8787".to_string()
}

fn attachment_text_response(filename: &str, body: String) -> HttpResponse {
    HttpResponse {
        status: 200,
        content_type: Some("text/plain; charset=utf-8".to_string()),
        extra_headers: vec![(
            "Content-Disposition".to_string(),
            format!("attachment; filename=\"{filename}\""),
        )],
        body: body.into_bytes(),
    }
}

fn unregister_device_response(
    req: &HttpRequest,
    state: &ServerState,
    host_id: &str,
) -> HttpResponse {
    let purge = parse_bool_query(req, "purge");
    let result = {
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        match db::unregister_device(&conn, host_id, purge) {
            Ok(r) => r,
            Err(e) => return db_err_response(e),
        }
    };
    state.publish(
        "device_unregistered",
        Some(json!({
            "host_id": host_id,
            "purged": result.get("purged").cloned().unwrap_or(json!(false)),
        })),
    );
    HttpResponse::json(200, result)
}

fn parse_bool_query(req: &HttpRequest, key: &str) -> bool {
    matches!(
        req.query_param(key)
            .map(|s| s.to_ascii_lowercase())
            .as_deref(),
        Some("1" | "true" | "yes")
    )
}

fn parse_json_object(req: &HttpRequest) -> Result<Value, HttpResponse> {
    let val = req
        .json_body()
        .map_err(|e| HttpResponse::json(400, json!({"error": e})))?;
    if !val.is_object() {
        return Err(HttpResponse::json(
            400,
            json!({"error": "JSON body must be an object."}),
        ));
    }
    Ok(val)
}

fn path_segments(path: &str) -> Vec<&str> {
    path.trim_matches('/')
        .split('/')
        .filter(|s| !s.is_empty())
        .collect()
}

fn dispatch_request(
    req: &HttpRequest,
    state: &ServerState,
    peer_ip: &str,
    access: &RequestAccess,
    effective_required: bool,
) -> HttpResponse {
    if req.method == "OPTIONS" {
        return HttpResponse::empty(204);
    }
    if let Some(resp) = handle_access_route(req, state, peer_ip, access, effective_required) {
        return resp;
    }
    if let Some(resp) = handle_mcp_gateway_route(req, state, access, effective_required) {
        return resp;
    }
    if req.path == "/mcp" {
        let owner_actor = if access.is_owner() {
            Some(access.user().unwrap_or(access.via()))
        } else {
            None
        };
        return mcp::handle_mcp_request(req, state, owner_actor);
    }
    match req.method.as_str() {
        "GET" => handle_get(req, state),
        "POST" => handle_post(req, state, peer_ip),
        "PATCH" => handle_patch(req, state),
        "DELETE" => handle_delete(req, state),
        other => HttpResponse::json(405, json!({"error": format!("Method not allowed: {other}")})),
    }
}

fn serve_team_html(state: &ServerState) -> HttpResponse {
    if let Some(dir) = &state.web_dir {
        let candidate = dir.join("team.html");
        if candidate.is_file() {
            if let Ok(bytes) = std::fs::read(&candidate) {
                return HttpResponse::html(200, bytes);
            }
        }
    }
    HttpResponse::html(200, EMBEDDED_TEAM_HTML.as_bytes())
}

fn handle_get(req: &HttpRequest, state: &ServerState) -> HttpResponse {
    let path = req.path.as_str();
    let parts = path_segments(path);

    if matches!(path, "/" | "/team.html" | "/web/team.html") {
        return serve_team_html(state);
    }

    if path == "/health" {
        let mut payload = json!({
            "ok": true,
            "engine": "rust",
            "version": teamd_core::VERSION,
        });
        if let Some(rs) = &state.relay_status {
            payload["relay"] = rs.as_json();
        }
        return HttpResponse::json(200, payload);
    }

    if path == "/api/team/overview" {
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        return match db::get_overview(
            &conn,
            req.query_param("project_id"),
            req.query_param("milestone_id"),
        ) {
            Ok(data) => HttpResponse::json(200, data),
            Err(e) => db_err_response(e),
        };
    }

    if path == "/api/projects" {
        let include_archived = parse_bool_query(req, "include_archived");
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        return match db::list_projects(&conn, include_archived) {
            Ok(data) => HttpResponse::json(200, json!({"projects": data})),
            Err(e) => db_err_response(e),
        };
    }

    if parts.len() == 4
        && parts[0] == "api"
        && parts[1] == "projects"
        && parts[3] == "repo-todos"
    {
        let project_id = parts[2];
        let force_refresh = parse_bool_query(req, "refresh");
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        return match db::get_project(&conn, project_id) {
            Ok(Some(proj)) => {
                let local_path = proj
                    .get("local_path")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_string();
                let local_scanned = if local_path.is_empty() {
                    None
                } else {
                    teamd_core::todo_scan::scan_repo_todos(std::path::Path::new(&local_path))
                };
                if let Some(scanned) = local_scanned {
                    let mut val = serde_json::to_value(scanned).unwrap_or(Value::Null);
                    if let Some(obj) = val.as_object_mut() {
                        obj.insert("source".into(), json!("local"));
                    }
                    return HttpResponse::json(
                        200,
                        json!({
                            "project_id": project_id,
                            "local_path": local_path,
                            "source": "local",
                            "repo_todos": val,
                        }),
                    );
                }

                // Fallback to cached (or live GitHub-synced) remote TODO.md summary.
                let now = db::now_ms();
                let cached = db::get_project_remote_todos(&conn, project_id)
                    .ok()
                    .flatten();
                let stale = match &cached {
                    Some((_, synced_at)) => now.saturating_sub(*synced_at) > 300_000,
                    None => true,
                };
                let remote_val = if (force_refresh || stale) && state.github_client.is_some() {
                    if let Some(client) = state.github_client.as_ref() {
                        match github_sync::sync_project_remote_todos(&conn, project_id, client, now) {
                            Ok(Some(v)) => Some(v),
                            _ => cached.map(|(v, _)| v),
                        }
                    } else {
                        cached.map(|(v, _)| v)
                    }
                } else {
                    cached.map(|(v, _)| v)
                };

                let source = if remote_val.is_some() {
                    json!("github")
                } else {
                    Value::Null
                };
                HttpResponse::json(
                    200,
                    json!({
                        "project_id": project_id,
                        "local_path": local_path,
                        "source": source,
                        "repo_todos": remote_val,
                    }),
                )
            }
            Ok(None) => HttpResponse::json(
                404,
                json!({"error": format!("Project not found: {project_id}")}),
            ),
            Err(e) => db_err_response(e),
        };
    }

    if parts.as_slice() == ["api", "projects", parts.get(2).copied().unwrap_or("")]
        && parts.len() == 3
    {
        let project_id = parts[2];
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        return match db::get_project(&conn, project_id) {
            Ok(Some(proj)) => HttpResponse::json(200, json!({"project": proj})),
            Ok(None) => HttpResponse::json(
                404,
                json!({"error": format!("Project not found: {project_id}")}),
            ),
            Err(e) => db_err_response(e),
        };
    }

    // GET /api/projects/<id>/members — explicit project roster (UXI-R02)
    if parts.len() == 4
        && parts[0] == "api"
        && parts[1] == "projects"
        && parts[3] == "members"
    {
        let project_id = parts[2];
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        if db::get_project(&conn, project_id)
            .ok()
            .flatten()
            .is_none()
        {
            return HttpResponse::json(
                404,
                json!({"error": format!("Project not found: {project_id}")}),
            );
        }
        return match db::list_project_members(&conn, project_id) {
            Ok(members) => HttpResponse::json(
                200,
                json!({"project_id": project_id, "members": members}),
            ),
            Err(e) => db_err_response(e),
        };
    }

    if path == "/api/milestones" {
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        return match db::list_milestones(&conn, req.query_param("project_id")) {
            Ok(data) => HttpResponse::json(200, json!({"milestones": data})),
            Err(e) => db_err_response(e),
        };
    }

    if path == "/api/wbs" {
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        return match db::get_wbs(&conn, req.query_param("project_id")) {
            Ok(data) => HttpResponse::json(200, data),
            Err(e) => db_err_response(e),
        };
    }

    if path == "/api/inflight" {
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        return match inflight::build_inflight_board(&conn, req.query_param("project_id"), None) {
            Ok(data) => HttpResponse::json(200, data),
            Err(e) => db_err_response(e),
        };
    }

    if path == "/api/tasks" {
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        return match db::list_tasks(
            &conn,
            req.query_param("project_id"),
            req.query_param("milestone_id"),
            req.query_param("status"),
            req.query_param("area_id"),
        ) {
            Ok(mut data) => {
                if let Some(host) = req.query_param("assignee_host") {
                    data.retain(|t| {
                        t.get("assignee_host")
                            .and_then(Value::as_str)
                            .map(|h| h == host)
                            .unwrap_or(false)
                            || t.get("assignee_id")
                                .and_then(Value::as_str)
                                .map(|a| a == host)
                                .unwrap_or(false)
                    });
                }
                HttpResponse::json(200, json!({"tasks": data}))
            }
            Err(e) => db_err_response(e),
        };
    }

    // GET /api/tasks/<id>
    if parts.len() == 3 && parts[0] == "api" && parts[1] == "tasks" {
        let task_id = parts[2];
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        return match db::get_task(&conn, task_id) {
            Ok(Some(task)) => HttpResponse::json(200, task),
            Ok(None) => HttpResponse::json(404, json!({"error": format!("Task not found: {task_id}")})),
            Err(e) => db_err_response(e),
        };
    }

    // GET /api/tasks/<id>/audit
    if parts.len() == 4 && parts[0] == "api" && parts[1] == "tasks" && parts[3] == "audit" {
        let task_id = parts[2];
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        return match db::list_task_audit(&conn, task_id) {
            Ok(audit) => HttpResponse::json(200, json!({"task_id": task_id, "audit": audit})),
            Err(e) => db_err_response(e),
        };
    }

    // GET /api/tasks/<id>/evidence
    if parts.len() == 4 && parts[0] == "api" && parts[1] == "tasks" && parts[3] == "evidence" {
        let task_id = parts[2];
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        return match evidence::list_task_evidence(&conn, task_id) {
            Ok(items) => HttpResponse::json(200, json!({"task_id": task_id, "evidence": items})),
            Err(e) => evidence_err_response(e),
        };
    }

    // GET /api/tasks/<id>/timeline — unified chronological comment/audit/evidence feed (UXI-R01)
    if parts.len() == 4 && parts[0] == "api" && parts[1] == "tasks" && parts[3] == "timeline" {
        let task_id = parts[2];
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        return match db::get_task_timeline(&conn, task_id) {
            Ok(entries) => {
                HttpResponse::json(200, json!({"task_id": task_id, "entries": entries}))
            }
            Err(e) => db_err_response(e),
        };
    }

    // GET /api/areas/<id>/commits — persisted recent commits w/ local git fallback (UXI-R01)
    if parts.len() == 4 && parts[0] == "api" && parts[1] == "areas" && parts[3] == "commits" {
        let area_id = parts[2];
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        let area = match db::list_areas(&conn, None) {
            Ok(areas) => areas
                .into_iter()
                .find(|a| a.get("area_id").and_then(Value::as_str) == Some(area_id)),
            Err(e) => return db_err_response(e),
        };
        let Some(area) = area else {
            return HttpResponse::json(
                404,
                json!({"error": format!("Area not found: {area_id}")}),
            );
        };
        let branch = area
            .get("branch")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let mut commits = area
            .get("recent_commits")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        // Refresh from local git log when nothing is persisted yet.
        if commits.is_empty() {
            let project_id = area
                .get("project_id")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let local_path = db::get_project(&conn, &project_id)
                .ok()
                .flatten()
                .and_then(|p| {
                    p.get("local_path")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(String::from)
                })
                .unwrap_or_default();
            if !local_path.is_empty() && db::is_safe_git_branch_ref(&branch) {
                if let Some(fetched) =
                    github_sync::local_git_recent_commits(&local_path, &branch)
                {
                    if !fetched.is_empty() {
                        let _ = db::update_area_git_context(
                            &conn,
                            area_id,
                            Some(&fetched),
                            None,
                            None,
                            None,
                            None,
                            None,
                            None,
                            None,
                        );
                        commits = fetched;
                    }
                }
            }
        }
        return HttpResponse::json(
            200,
            json!({"area_id": area_id, "branch": branch, "commits": commits}),
        );
    }

    if path == "/api/areas" {
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        return match db::list_areas(&conn, req.query_param("project_id")) {
            Ok(data) => HttpResponse::json(200, json!({"areas": data})),
            Err(e) => db_err_response(e),
        };
    }

    if path == "/api/inbox" {
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        return match db::list_inbox(&conn, req.query_param("project_id")) {
            Ok(data) => {
                let total = data.len();
                HttpResponse::json(200, json!({"items": data, "total": total}))
            }
            Err(e) => db_err_response(e),
        };
    }

    if path == "/api/threads" {
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        return match db::list_threads(
            &conn,
            req.query_param("project_id"),
            req.query_param("area_id"),
            req.query_param("kind"),
            req.query_param("status"),
        ) {
            Ok(data) => HttpResponse::json(200, json!({"threads": data})),
            Err(e) => db_err_response(e),
        };
    }

    // GET /api/threads/<id>
    if parts.len() == 3 && parts[0] == "api" && parts[1] == "threads" {
        let thread_id = parts[2];
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        return match db::get_thread_detail(&conn, thread_id) {
            Ok(detail) => HttpResponse::json(200, detail),
            Err(e) => db_err_response(e),
        };
    }

    // GET /api/threads/<id>/interactions
    if parts.len() == 4 && parts[0] == "api" && parts[1] == "threads" && parts[3] == "interactions" {
        let thread_id = parts[2];
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        return match db::list_thread_interactions(
            &conn,
            Some(thread_id),
            req.query_param("status"),
            db::now_ms(),
        ) {
            Ok(items) => HttpResponse::json(200, json!({"interactions": items})),
            Err(e) => db_err_response(e),
        };
    }

    // GET /api/interactions?thread_id=<id>&status=<open|answered|dismissed|expired>
    if path == "/api/interactions" {
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        return match db::list_thread_interactions(
            &conn,
            req.query_param("thread_id"),
            req.query_param("status"),
            db::now_ms(),
        ) {
            Ok(items) => HttpResponse::json(200, json!({"interactions": items})),
            Err(e) => db_err_response(e),
        };
    }

    if path == "/api/devices" {
        // UXI-R02: optional project scoping — devices are annotated with
        // `in_project` + `project_ids`, and the unified participant roster is
        // returned alongside (all projects when no project_id is given).
        let project_id = req
            .query_param("project_id")
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        let devices = match db::list_devices_scoped(&conn, project_id) {
            Ok(d) => d,
            Err(e) => return db_err_response(e),
        };
        let participants = match db::list_project_participants(&conn, project_id) {
            Ok(p) => p,
            Err(e) => return db_err_response(e),
        };
        return HttpResponse::json(
            200,
            json!({
                "devices": devices,
                "project_id": project_id,
                "project_participants": participants,
            }),
        );
    }

    // GET /api/devices/installer?os=macos|linux|windows&code=<raw_code>&teamd_url=<url>
    if path == "/api/devices/installer" {
        let os_raw = req.query_param("os").unwrap_or("macos");
        let target_os = match TargetOs::parse(os_raw) {
            Ok(os) => os,
            Err(msg) => return HttpResponse::json(400, json!({"error": msg})),
        };
        let code = req.query_param("code").unwrap_or("").trim();
        let validated = {
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            match db::validate_enrollment_code(&conn, code) {
                Ok(v) => v,
                Err(e) => return db_err_response(e),
            }
        };
        let stored_url = validated
            .get("teamd_url")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty());
        let teamd_url = derive_teamd_url(req, req.query_param("teamd_url").or(stored_url));
        let display_name = validated
            .get("display_name")
            .and_then(Value::as_str)
            .unwrap_or("");
        let (filename, script) =
            installer::render_installer(target_os, code, &teamd_url, display_name);
        return attachment_text_response(filename, script);
    }

    // GET /api/devices/uninstaller?os=macos|linux|windows&host_id=<id>&teamd_url=<url>
    if path == "/api/devices/uninstaller" {
        let os_raw = req.query_param("os").unwrap_or("macos");
        let target_os = match TargetOs::parse(os_raw) {
            Ok(os) => os,
            Err(msg) => return HttpResponse::json(400, json!({"error": msg})),
        };
        let host_id = req.query_param("host_id").unwrap_or("").trim();
        let teamd_url = derive_teamd_url(req, req.query_param("teamd_url"));
        let (filename, script) = installer::render_uninstaller(target_os, host_id, &teamd_url);
        return attachment_text_response(filename, script);
    }

    HttpResponse::json(404, json!({"error": format!("Not found: {path}")}))
}

fn handle_post(req: &HttpRequest, state: &ServerState, peer_ip: &str) -> HttpResponse {
    let path = req.path.as_str();
    let parts = path_segments(path);

    // POST /api/auth/logout
    if path == "/api/auth/logout" {
        let cookie = AuthConfig::clear_session_cookie(is_https_request(req));
        return HttpResponse::json(200, json!({"ok": true, "authenticated": false}))
            .with_header("Set-Cookie", cookie);
    }

    let body = match parse_json_object(req) {
        Ok(b) => b,
        Err(resp) => return resp,
    };

    // POST /api/auth/login
    if path == "/api/auth/login" {
        if !state.auth.mode.password_enabled() {
            return HttpResponse::json(
                403,
                json!({"error": "Password login is disabled for current auth_mode."}),
            );
        }
        let rate_key = client_rate_key(req, peer_ip);
        if state.rate_limiter.is_limited(&rate_key) {
            return HttpResponse::json(
                429,
                json!({"error": "Too many failed login attempts. Try again later."}),
            );
        }
        let username = body
            .get("username")
            .and_then(Value::as_str)
            .unwrap_or("");
        let password = body
            .get("password")
            .and_then(Value::as_str)
            .unwrap_or("");
        if !state.auth.verify_login_credentials(username, password) {
            state.rate_limiter.record_failure(&rate_key);
            return HttpResponse::json(401, json!({"error": "Invalid username or password."}));
        }
        state.rate_limiter.clear(&rate_key);
        let cookie = state
            .auth
            .issue_session_cookie(&state.auth.admin_user, is_https_request(req));
        return HttpResponse::json(
            200,
            json!({
                "ok": true,
                "authenticated": true,
                "user": state.auth.admin_user,
                "provider": "password",
            }),
        )
        .with_header("Set-Cookie", cookie);
    }

    // POST /evidence
    if path == "/evidence" {
        let token = req.bearer_token().unwrap_or("");
        let result = {
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            evidence::ingest_evidence(
                &conn,
                &body,
                token,
                &state.evidence_dir,
                state.require_cross_device,
                None,
            )
        };
        return match result {
            Ok(res) => {
                let status = evidence::evidence_result_status_code(&res);
                if status == 200 {
                    state.publish(
                        "evidence_ingested",
                        Some(json!({
                            "task_id": res.get("task_id").cloned().unwrap_or(Value::Null),
                            "evidence_id": res.get("evidence_id").cloned().unwrap_or(Value::Null),
                            "task_status": res.get("task_status").cloned().unwrap_or(Value::Null),
                        })),
                    );
                } else {
                    state.publish(
                        "evidence_rejected",
                        Some(json!({
                            "task_id": res.get("task_id").cloned().unwrap_or(Value::Null),
                            "evidence_id": res.get("evidence_id").cloned().unwrap_or(Value::Null),
                            "task_status": res.get("task_status").cloned().unwrap_or(Value::Null),
                            "reject_reason": res.get("reject_reason").cloned().unwrap_or(Value::Null),
                        })),
                    );
                }
                if let (Some(client), Some(auto_tid)) = (
                    state.broker_client.as_ref(),
                    res.get("auto_thread_id")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty()),
                ) {
                    let thread_opt = {
                        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
                        db::get_thread_detail(&conn, auto_tid)
                            .ok()
                            .map(|v| v.get("thread").cloned().unwrap_or(v))
                    };
                    if let Some(th) = thread_opt {
                        let title = th.get("title").and_then(Value::as_str).unwrap_or(auto_tid).to_string();
                        let kind = th.get("kind").and_then(Value::as_str).unwrap_or("risk").to_string();
                        let sev = th.get("severity").and_then(Value::as_str).unwrap_or("warn").to_string();
                        let area = th.get("area_id").and_then(Value::as_str).map(String::from);
                        let summary_body = res
                            .get("reject_reason")
                            .and_then(Value::as_str)
                            .unwrap_or("자동 위험/차단 스레드가 열렸습니다.")
                            .to_string();
                        let (push_text, choices) = broker_client::format_need_you_push_message(
                            &title,
                            &kind,
                            &sev,
                            area.as_deref(),
                            &summary_body,
                            auto_tid,
                            None,
                        );
                        let client_clone = client.clone();
                        thread::spawn(move || {
                            let _ = client_clone.notify_human(&push_text, &choices);
                        });
                    }
                }
                HttpResponse::json(status, res)
            }
            Err(e) => evidence_err_response(e),
        };
    }

    // POST /heartbeat
    if path == "/heartbeat" {
        let token = req.bearer_token().unwrap_or("");
        let (device_host_id, updated) = {
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            let device = match evidence::authenticate_device_token(&conn, token) {
                Ok(Some(d)) => d,
                Ok(None) => {
                    return HttpResponse::json(
                        401,
                        json!({"error": "Invalid or revoked device token."}),
                    );
                }
                Err(e) => return evidence_err_response(e),
            };
            let task_id = body
                .get("task_id")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("");
            if task_id.is_empty() {
                return HttpResponse::json(400, json!({"error": "task_id is required."}));
            }
            let host_id = device
                .get("host_id")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let peer_id = body
                .get("peer_id")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or(&host_id);
            let fork_id = body.get("fork_id").and_then(Value::as_str);
            let phase = body.get("phase").and_then(Value::as_str);
            let task_kind = body
                .get("task_kind")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or("coding");

            match state_machine::record_heartbeat(
                &conn, task_id, &host_id, peer_id, fork_id, phase, task_kind, None,
            ) {
                Ok(u) => (host_id, u),
                Err(e) => return db_err_response(e),
            }
        };

        state.publish(
            "heartbeat",
            Some(json!({
                "task_id": body.get("task_id").and_then(Value::as_str).unwrap_or(""),
                "host_id": device_host_id,
                "status": updated.get("status").cloned().unwrap_or(Value::Null),
            })),
        );
        return HttpResponse::json(200, updated);
    }

    // POST /api/projects
    if path == "/api/projects" {
        let created = {
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            match db::create_project(&conn, &body) {
                Ok(c) => c,
                Err(e) => return db_err_response(e),
            }
        };
        state.publish(
            "project_created",
            Some(json!({"project_id": created.get("project_id").cloned().unwrap_or(Value::Null)})),
        );
        return HttpResponse::json(201, json!({"project": created}));
    }

    // POST /api/milestones
    if path == "/api/milestones" {
        let notify_agents = body
            .get("notify_agents")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let created = {
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            let mut ms = match db::create_milestone(&conn, &body) {
                Ok(c) => c,
                Err(e) => return db_err_response(e),
            };
            if notify_agents {
                let ms_id = ms
                    .get("milestone_id")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let broadcast_info = match broker_client::broadcast_milestone_to_broker(
                    &conn,
                    &ms_id,
                    state.broker_client.as_ref(),
                    db::now_ms(),
                ) {
                    Ok(info) => info,
                    Err(e) => return broker_err_response(e),
                };
                if let Some(obj) = ms.as_object_mut() {
                    obj.insert(
                        "last_broadcast_at".to_string(),
                        broadcast_info
                            .get("last_broadcast_at")
                            .cloned()
                            .unwrap_or(Value::Null),
                    );
                    obj.insert(
                        "notified_count".to_string(),
                        broadcast_info
                            .get("notified_count")
                            .cloned()
                            .unwrap_or(json!(0)),
                    );
                    obj.insert("broadcast".to_string(), broadcast_info);
                }
            }
            ms
        };
        state.publish(
            "milestone_created",
            Some(json!({
                "milestone_id": created.get("milestone_id").cloned().unwrap_or(Value::Null),
                "notified_count": created.get("notified_count").cloned().unwrap_or(json!(0)),
            })),
        );
        return HttpResponse::json(201, created);
    }

    // POST /api/milestones/<id>/broadcast
    if parts.len() == 4
        && parts[0] == "api"
        && parts[1] == "milestones"
        && parts[3] == "broadcast"
    {
        let milestone_id = parts[2];
        let result = {
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            match broker_client::broadcast_milestone_to_broker(
                &conn,
                milestone_id,
                state.broker_client.as_ref(),
                db::now_ms(),
            ) {
                Ok(r) => r,
                Err(e) => return broker_err_response(e),
            }
        };
        state.publish(
            "milestone_broadcast",
            Some(json!({
                "milestone_id": milestone_id,
                "notified_count": result.get("notified_count").cloned().unwrap_or(json!(0)),
                "mode": result.get("mode").cloned().unwrap_or(Value::Null),
            })),
        );
        return HttpResponse::json(200, result);
    }

    // POST /api/tasks
    if path == "/api/tasks" {
        let created = {
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            match db::create_task(&conn, &body) {
                Ok(c) => c,
                Err(e) => return db_err_response(e),
            }
        };
        state.publish(
            "task_created",
            Some(json!({"task_id": created.get("task_id").cloned().unwrap_or(Value::Null)})),
        );
        return HttpResponse::json(201, created);
    }

    // POST /api/tasks/<id>/comments
    if parts.len() == 4 && parts[0] == "api" && parts[1] == "tasks" && parts[3] == "comments" {
        let task_id = parts[2];
        let author = body
            .get("author")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or("human");
        let comment_body = body.get("body").and_then(Value::as_str).unwrap_or("");
        let mentions: Option<Vec<String>> = body
            .get("mentions")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(String::from))
                    .collect()
            });
        let evidence_ref = body.get("evidence_ref").and_then(Value::as_str);
        let entry_kind = body.get("entry_kind").and_then(Value::as_str);
        let notify_last_agent_flag = match body_bool_field(&body, "notify_last_agent") {
            Ok(opt) => opt.unwrap_or(false),
            Err(resp) => return resp,
        };
        let notify_wake_flag = match body_bool_field(&body, "notify_wake") {
            Ok(opt) => opt.unwrap_or(false),
            Err(resp) => return resp,
        };
        let notify_last_agent = notify_last_agent_flag || notify_wake_flag;
        let mode = match body_mode_field(&body) {
            Ok(m) => m,
            Err(resp) => return resp,
        };

        let (comment, wake_peer) = {
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            let c = match db::add_task_comment(
                &conn,
                task_id,
                author,
                comment_body,
                mentions.as_deref(),
                evidence_ref,
                entry_kind,
            ) {
                Ok(c) => c,
                Err(e) => return db_err_response(e),
            };
            let peer = if notify_last_agent {
                db::find_last_agent_peer_for_task(&conn, task_id).ok().flatten()
            } else {
                None
            };
            (c, peer)
        };
        state.publish("task_comment", Some(json!({"task_id": task_id})));
        let mut payload = comment;
        // UXI-R01: `ok` marker for API contract smoke checks (additive).
        payload["ok"] = Value::from(true);
        if notify_last_agent {
            // Best-effort idle-agent wake; the comment write already succeeded.
            let wake_attempted_peer = wake_peer.clone();
            let woken_peer = attempt_agent_wake(
                state,
                "task",
                task_id,
                wake_peer,
                &mode,
                comment_body,
                author,
            );
            payload["wake_attempted_peer"] = wake_attempted_peer.into();
            payload["woken_peer"] = woken_peer.into();
        }
        return HttpResponse::json(201, payload);
    }

    // POST /api/tasks/<id>/assign
    if parts.len() == 4 && parts[0] == "api" && parts[1] == "tasks" && parts[3] == "assign" {
        let task_id = parts[2];
        let assignee_id = body
            .get("assignee_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        if assignee_id.is_empty() {
            return HttpResponse::json(400, json!({"error": "assignee_id is required."}));
        }
        let dispatch_broker = body
            .get("dispatch_broker")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let verifier_id = body.get("verifier_id").and_then(Value::as_str);
        let actor = body
            .get("actor")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or("human");
        let broker_msg_id = body.get("broker_msg_id").and_then(Value::as_i64);

        let updated = {
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            let mut task = match state_machine::assign_task(
                &conn,
                task_id,
                assignee_id,
                verifier_id,
                actor,
                broker_msg_id,
                None,
            ) {
                Ok(u) => u,
                Err(e) => return db_err_response(e),
            };
            if dispatch_broker {
                if let Some(client) = &state.broker_client {
                    let dispatch_info = match client.dispatch_task_to_broker(&conn, task_id, db::now_ms()) {
                        Ok(info) => info,
                        Err(e) => return broker_err_response(e),
                    };
                    if let Ok(Some(refreshed)) = db::get_task(&conn, task_id) {
                        task = refreshed;
                    }
                    if let Some(obj) = task.as_object_mut() {
                        obj.insert("dispatch".to_string(), dispatch_info);
                    }
                }
            }
            task
        };

        state.publish(
            "task_assigned",
            Some(json!({
                "task_id": task_id,
                "assignee_id": updated.get("assignee_id").cloned().unwrap_or(Value::Null),
                "status": updated.get("status").cloned().unwrap_or(Value::Null),
            })),
        );
        return HttpResponse::json(200, updated);
    }

    // POST /api/tasks/<id>/dispatch
    if parts.len() == 4 && parts[0] == "api" && parts[1] == "tasks" && parts[3] == "dispatch" {
        let task_id = parts[2];
        let Some(client) = &state.broker_client else {
            return HttpResponse::json(
                400,
                json!({"error": "Broker client is not configured (--broker-url required)."}),
            );
        };
        let result = {
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            match client.dispatch_task_to_broker(&conn, task_id, db::now_ms()) {
                Ok(r) => r,
                Err(e) => return broker_err_response(e),
            }
        };
        state.publish("task_dispatched", Some(json!({"task_id": task_id})));
        return HttpResponse::json(200, result);
    }

    // POST /api/tasks/<id>/transition
    if parts.len() == 4 && parts[0] == "api" && parts[1] == "tasks" && parts[3] == "transition" {
        let task_id = parts[2];
        let new_status = body
            .get("status")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        if new_status.is_empty() {
            return HttpResponse::json(400, json!({"error": "status is required."}));
        }
        let actor = body
            .get("actor")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or("human");
        let close_reason = body.get("close_reason").and_then(Value::as_str);
        let assignee_id = body.get("assignee_id").and_then(Value::as_str);
        let priority = body.get("priority").and_then(Value::as_str);

        let updated = {
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            match db::transition_task(
                &conn,
                task_id,
                new_status,
                actor,
                close_reason,
                assignee_id,
                priority,
            ) {
                Ok(u) => u,
                Err(e) => return db_err_response(e),
            }
        };
        state.publish(
            "task_transition",
            Some(json!({
                "task_id": task_id,
                "status": updated.get("status").cloned().unwrap_or(Value::Null),
            })),
        );
        return HttpResponse::json(200, updated);
    }

    // POST /api/areas
    if path == "/api/areas" {
        let created = {
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            match db::create_area(&conn, &body) {
                Ok(c) => c,
                Err(e) => return db_err_response(e),
            }
        };
        state.publish(
            "area_created",
            Some(json!({"area_id": created.get("area_id").cloned().unwrap_or(Value::Null)})),
        );
        return HttpResponse::json(201, created);
    }

    // POST /api/areas/<id>/approve
    if parts.len() == 4 && parts[0] == "api" && parts[1] == "areas" && parts[3] == "approve" {
        let area_id = parts[2];
        let approved_by = body
            .get("approved_by")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or("human");
        let updated = {
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            match db::approve_area(&conn, area_id, approved_by) {
                Ok(u) => u,
                Err(e) => return db_err_response(e),
            }
        };
        state.publish(
            "area_approved",
            Some(json!({"area_id": updated.get("area_id").cloned().unwrap_or(Value::Null)})),
        );
        return HttpResponse::json(200, updated);
    }

    // POST /api/threads/bulk-reply
    if path == "/api/threads/bulk-reply" {
        return handle_threads_bulk_reply(state, &body);
    }

    // POST /api/threads
    if path == "/api/threads" {
        let created = {
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            match db::create_thread(&conn, &body) {
                Ok(c) => c,
                Err(e) => return db_err_response(e),
            }
        };
        if let Some(client) = state.broker_client.as_ref() {
            let status_str = created.get("status").and_then(Value::as_str).unwrap_or("");
            let kind_str = created.get("kind").and_then(Value::as_str).unwrap_or("");
            if status_str == "needs_human"
                || matches!(kind_str, "decision" | "risk" | "blocker")
            {
                let tid = created.get("thread_id").and_then(Value::as_str).unwrap_or("");
                let title = created.get("title").and_then(Value::as_str).unwrap_or(tid);
                let sev = created.get("severity").and_then(Value::as_str).unwrap_or("warn");
                let area = created.get("area_id").and_then(Value::as_str);
                let initial_body = body.get("body").and_then(Value::as_str).unwrap_or("");
                let (push_text, choices) = broker_client::format_need_you_push_message(
                    title,
                    kind_str,
                    sev,
                    area,
                    initial_body,
                    tid,
                    None,
                );
                let client_clone = client.clone();
                thread::spawn(move || {
                    let _ = client_clone.notify_human(&push_text, &choices);
                });
            }
        }
        state.publish(
            "thread_created",
            Some(json!({"thread_id": created.get("thread_id").cloned().unwrap_or(Value::Null)})),
        );
        return HttpResponse::json(201, created);
    }

    // POST /api/threads/<id>/interactions
    if parts.len() == 4 && parts[0] == "api" && parts[1] == "threads" && parts[3] == "interactions" {
        return handle_interaction_create(state, parts[2], &body);
    }

    // POST /api/interactions/<id>/answer
    if parts.len() == 4 && parts[0] == "api" && parts[1] == "interactions" && parts[3] == "answer" {
        return handle_interaction_answer(state, parts[2], &body);
    }

    // POST /api/interactions/<id>/dismiss
    if parts.len() == 4
        && parts[0] == "api"
        && parts[1] == "interactions"
        && parts[3] == "dismiss"
    {
        return handle_interaction_dismiss(state, parts[2], &body);
    }

    // POST /api/threads/<id>/comments
    if parts.len() == 4 && parts[0] == "api" && parts[1] == "threads" && parts[3] == "comments" {
        let thread_id = parts[2];
        let author = body
            .get("author")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or("human");
        let comment_body = body.get("body").and_then(Value::as_str).unwrap_or("");
        let mentions: Option<Vec<String>> = body
            .get("mentions")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(String::from))
                    .collect()
            });
        let evidence_ref = body.get("evidence_ref").and_then(Value::as_str);
        let notify_last_agent_flag = match body_bool_field(&body, "notify_last_agent") {
            Ok(opt) => opt.unwrap_or(false),
            Err(resp) => return resp,
        };
        let notify_wake_flag = match body_bool_field(&body, "notify_wake") {
            Ok(opt) => opt.unwrap_or(false),
            Err(resp) => return resp,
        };
        let notify_last_agent = notify_last_agent_flag || notify_wake_flag;
        let mode = match body_mode_field(&body) {
            Ok(m) => m,
            Err(resp) => return resp,
        };

        let (comment, wake_peer) = {
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            let c = match db::add_thread_comment(
                &conn,
                thread_id,
                author,
                comment_body,
                mentions.as_deref(),
                evidence_ref,
            ) {
                Ok(c) => c,
                Err(e) => return db_err_response(e),
            };
            if let Some(client) = &state.broker_client {
                let _ = client.notify_thread_mentions(&conn, thread_id, &c);
            }
            let peer = if notify_last_agent {
                db::find_last_agent_peer_for_thread(&conn, thread_id).ok().flatten()
            } else {
                None
            };
            (c, peer)
        };
        state.publish("thread_comment", Some(json!({"thread_id": thread_id})));
        let mut payload = comment;
        if notify_last_agent {
            // Best-effort idle-agent wake; the comment write above already
            // succeeded and must never fail because the broker is offline.
            let wake_attempted_peer = wake_peer.clone();
            let woken_peer = attempt_agent_wake(
                state,
                "thread",
                thread_id,
                wake_peer,
                &mode,
                comment_body,
                author,
            );
            payload["wake_attempted_peer"] = wake_attempted_peer.into();
            payload["woken_peer"] = woken_peer.into();
        }
        return HttpResponse::json(201, payload);
    }

    // POST /api/threads/<id>/resolve
    if parts.len() == 4 && parts[0] == "api" && parts[1] == "threads" && parts[3] == "resolve" {
        let thread_id = parts[2];
        let resolution = body.get("resolution").and_then(Value::as_str).unwrap_or("");
        let decided_by = body
            .get("decided_by")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or("human");
        let create_followup_task = body
            .get("create_followup_task")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let followup_title = body.get("followup_title").and_then(Value::as_str);
        let followup_area_id = body.get("followup_area_id").and_then(Value::as_str);
        let selected_option_id = body.get("selected_option_id").and_then(Value::as_str);
        let selected_option_label = body.get("selected_option_label").and_then(Value::as_str);

        let result = {
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            match db::resolve_thread_with_options(
                &conn,
                thread_id,
                resolution,
                decided_by,
                create_followup_task,
                followup_title,
                followup_area_id,
                selected_option_id,
                selected_option_label,
            ) {
                Ok(r) => r,
                Err(e) => return db_err_response(e),
            }
        };
        state.publish("thread_resolved", Some(json!({"thread_id": thread_id})));
        return HttpResponse::json(200, result);
    }

    // POST /api/projects/<id>/sync-github
    if parts.len() == 4
        && parts[0] == "api"
        && parts[1] == "projects"
        && parts[3] == "sync-github"
    {
        let project_id = parts[2];
        let Some(client) = &state.github_client else {
            return HttpResponse::json(
                400,
                json!({"error": "GitHub 토큰이 설정되지 않았습니다 (GITHUB_TOKEN 환경변수 필요)"}),
            );
        };
        let result = {
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            match github_sync::sync_project_branches(&conn, project_id, client, db::now_ms()) {
                Ok(r) => r,
                Err(msg) => {
                    let status = if msg.starts_with("Project not found:") {
                        404
                    } else {
                        400
                    };
                    return HttpResponse::json(status, json!({"error": msg}));
                }
            }
        };
        state.publish(
            "github_synced",
            Some(json!({
                "project_id": project_id,
                "synced_areas": result.get("synced_areas").cloned().unwrap_or(json!(0)),
            })),
        );
        return HttpResponse::json(200, result);
    }

    // POST /api/projects/<id>/members — upsert explicit roster assignment (UXI-R02)
    if parts.len() == 4
        && parts[0] == "api"
        && parts[1] == "projects"
        && parts[3] == "members"
    {
        let project_id = parts[2];
        let peer_id = body
            .get("peer_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        if peer_id.is_empty() {
            return HttpResponse::json(400, json!({"error": "peer_id is required."}));
        }
        let project_role = body
            .get("project_role")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        let notes = body
            .get("notes")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        let owned_area_ids: Vec<String> = match body.get("owned_area_ids") {
            None | Some(Value::Null) => Vec::new(),
            Some(v @ Value::Array(_)) => v
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|x| x.as_str().map(str::trim).filter(|s| !s.is_empty()).map(String::from))
                .collect(),
            Some(Value::String(s)) => serde_json::from_str::<Vec<String>>(s)
                .unwrap_or_default()
                .into_iter()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect(),
            _ => {
                return HttpResponse::json(
                    400,
                    json!({"error": "owned_area_ids must be a list of area IDs."}),
                )
            }
        };
        let existed = {
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            db::list_project_members(&conn, project_id)
                .ok()
                .map(|members| {
                    members
                        .iter()
                        .any(|m| m.get("peer_id").and_then(Value::as_str) == Some(peer_id))
                })
                .unwrap_or(false)
        };
        let member = {
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            match db::upsert_project_member(
                &conn,
                project_id,
                peer_id,
                project_role,
                &owned_area_ids,
                notes,
            ) {
                Ok(m) => m,
                Err(e) => return db_err_response(e),
            }
        };
        state.publish(
            "team_update",
            Some(json!({
                "project_id": project_id,
                "peer_id": peer_id,
                "change": "project_members",
            })),
        );
        return HttpResponse::json(if existed { 200 } else { 201 }, member);
    }

    // POST /api/devices/mcp-token
    if path == "/api/devices/mcp-token" {
        let default_origin = derive_teamd_url(req, None);
        return mcp::handle_issue_mcp_token(req, &body, &default_origin, state);
    }

    // POST /api/devices/enroll-token
    if path == "/api/devices/enroll-token" {
        let os_raw = body.get("os").and_then(Value::as_str).unwrap_or("macos");
        let target_os = match TargetOs::parse(os_raw) {
            Ok(os) => os,
            Err(msg) => return HttpResponse::json(400, json!({"error": msg})),
        };
        let display_name = body
            .get("display_name")
            .and_then(Value::as_str)
            .unwrap_or("");
        let teamd_url = derive_teamd_url(req, body.get("teamd_url").and_then(Value::as_str));
        let ttl_sec = body.get("ttl_sec").and_then(Value::as_i64).unwrap_or(1800);
        let ttl_ms = ttl_sec.saturating_mul(1000);

        let created = {
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            match db::create_enrollment_code(
                &conn,
                target_os.as_str(),
                display_name,
                &teamd_url,
                ttl_ms,
            ) {
                Ok(c) => c,
                Err(e) => return db_err_response(e),
            }
        };

        let code = created.get("code").and_then(Value::as_str).unwrap_or("");
        let installer_url = format!(
            "/api/devices/installer?os={}&code={}&teamd_url={}",
            target_os.as_str(),
            installer::percent_encode(code),
            installer::percent_encode(&teamd_url)
        );
        let one_liner = match target_os {
            TargetOs::Macos | TargetOs::Linux => {
                format!("curl -fsSL \"{teamd_url}{installer_url}\" | bash")
            }
            TargetOs::Windows => format!("irm \"{teamd_url}{installer_url}\" | iex"),
        };

        return HttpResponse::json(
            201,
            json!({
                "code": code,
                "os": target_os.as_str(),
                "display_name": created.get("display_name").cloned().unwrap_or_else(|| json!("")),
                "teamd_url": teamd_url,
                "expires_at": created.get("expires_at").cloned().unwrap_or(Value::Null),
                "installer_url": installer_url,
                "one_liner": one_liner,
            }),
        );
    }

    // POST /api/devices/enroll
    if path == "/api/devices/enroll" {
        let code = body.get("code").and_then(Value::as_str).unwrap_or("");
        let host_id = body.get("host_id").and_then(Value::as_str).unwrap_or("");
        let display_name = body.get("display_name").and_then(Value::as_str);
        let tailscale_ip = body.get("tailscale_ip").and_then(Value::as_str);
        let peer_id = body.get("peer_id").and_then(Value::as_str);
        let role = body.get("role").and_then(Value::as_str);

        let enrolled = {
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            match db::consume_enrollment_code_and_register(
                &conn,
                code,
                host_id,
                display_name,
                tailscale_ip,
                peer_id,
                role,
            ) {
                Ok(e) => e,
                Err(e) => return db_err_response(e),
            }
        };
        state.publish(
            "device_enrolled",
            Some(json!({
                "host_id": enrolled.get("host_id").cloned().unwrap_or(Value::Null),
                "display_name": enrolled.get("display_name").cloned().unwrap_or(Value::Null),
            })),
        );
        return HttpResponse::json(201, enrolled);
    }

    // POST /api/devices
    if path == "/api/devices" {
        let created = {
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            match db::create_device(&conn, &body) {
                Ok(c) => c,
                Err(e) => return db_err_response(e),
            }
        };
        state.publish(
            "device_created",
            Some(json!({"host_id": created.get("host_id").cloned().unwrap_or(Value::Null)})),
        );
        return HttpResponse::json(201, created);
    }

    // POST /api/devices/<host_id>/rotate-token
    if parts.len() == 4
        && parts[0] == "api"
        && parts[1] == "devices"
        && parts[3] == "rotate-token"
    {
        let host_id = parts[2];
        let rotated = {
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            match db::rotate_device_token(&conn, host_id) {
                Ok(r) => r,
                Err(e) => return db_err_response(e),
            }
        };
        state.publish("device_token_rotated", Some(json!({"host_id": host_id})));
        return HttpResponse::json(200, rotated);
    }

    // POST /api/devices/<host_id>/revoke
    if parts.len() == 4 && parts[0] == "api" && parts[1] == "devices" && parts[3] == "revoke" {
        return unregister_device_response(req, state, parts[2]);
    }

    // POST /api/broker/sync
    if path == "/api/broker/sync" {
        let Some(client) = &state.broker_client else {
            return HttpResponse::json(400, json!({"error": "broker_url not configured"}));
        };
        let result = {
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            match client.sync_peers_to_db(&conn, db::now_ms()) {
                Ok(r) => r,
                Err(e) => return HttpResponse::json(502, json!({"error": e.message})),
            }
        };
        state.publish(
            "broker_synced",
            Some(json!({
                "hosts_synced": result.get("hosts_synced").cloned().unwrap_or(json!(0)),
                "members_synced": result.get("members_synced").cloned().unwrap_or(json!(0)),
                "total_peers": result.get("total_peers").cloned().unwrap_or(json!(0)),
            })),
        );
        return HttpResponse::json(200, result);
    }

    // POST /api/dev/reset-seed
    if path == "/api/dev/reset-seed" {
        let summary = {
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            if let Err(e) = seed::seed_demo_data(&conn, true) {
                return db_err_response(e);
            }
            seed_summary(&conn)
        };
        state.publish("seed_reset", None);
        return HttpResponse::json(200, summary);
    }

    HttpResponse::json(404, json!({"error": format!("Not found: {path}")}))
}

// ---------------------------------------------------------------------------
// BB-05/BB-06 interaction, bulk-reply, and idle-agent wake handlers
// ---------------------------------------------------------------------------

/// Read an optional boolean body field (rejecting non-boolean values).
fn body_bool_field(body: &Value, key: &str) -> Result<Option<bool>, HttpResponse> {
    match body.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        Some(_) => Err(HttpResponse::json(
            400,
            json!({"error": format!("{key} must be a boolean.")}),
        )),
    }
}

/// Read the optional `mode` body field, defaulting to `"queue"`.
fn body_mode_field(body: &Value) -> Result<String, HttpResponse> {
    match body.get("mode") {
        None | Some(Value::Null) => Ok("queue".to_string()),
        Some(Value::String(s)) => {
            let m = s.trim();
            if matches!(m, "queue" | "steer") {
                Ok(m.to_string())
            } else {
                Err(HttpResponse::json(
                    400,
                    json!({"error": "mode must be 'queue' or 'steer'."}),
                ))
            }
        }
        Some(_) => Err(HttpResponse::json(
            400,
            json!({"error": "mode must be 'queue' or 'steer'."}),
        )),
    }
}

/// Best-effort idle-agent wake through the broker, publishing an `agent_wake`
/// SSE event with `{target_kind, target_id, peer_id, mode, delivered}`.
/// Returns the woken peer id only when the broker push was actually delivered;
/// broker-outage failures are swallowed (never fail an already-written comment).
fn attempt_agent_wake(
    state: &ServerState,
    target_kind: &str,
    target_id: &str,
    peer_id: Option<String>,
    mode: &str,
    body: &str,
    by: &str,
) -> Option<String> {
    let Some(peer) = peer_id else {
        state.publish(
            "agent_wake",
            Some(json!({
                "target_kind": target_kind,
                "target_id": target_id,
                "peer_id": Value::Null,
                "mode": mode,
                "delivered": false,
            })),
        );
        return None;
    };
    let delivered = match state.broker_client.as_ref() {
        Some(client) => client
            .wake_idle_agent(target_kind, target_id, &peer, mode, body, by)
            .is_ok(),
        None => false,
    };
    state.publish(
        "agent_wake",
        Some(json!({
            "target_kind": target_kind,
            "target_id": target_id,
            "peer_id": peer.clone(),
            "mode": mode,
            "delivered": delivered,
        })),
    );
    if delivered {
        Some(peer)
    } else {
        None
    }
}

/// Build a readable human summary comment for an answered interaction.
fn format_interaction_answer_comment(interaction: &Value, answered_by: &str) -> String {
    let questions: Vec<Value> = interaction
        .get("questions")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let answers: Vec<Value> = interaction
        .get("answers")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    let mut lines = vec![format!(
        "[질문 카드 응답] {answered_by}이(가) 질문 {}건에 응답했습니다.",
        questions.len()
    )];
    for q in &questions {
        let qid = q.get("id").and_then(Value::as_str).unwrap_or("");
        let header = q
            .get("header")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(qid);
        let options = q.get("options").and_then(Value::as_array).cloned().unwrap_or_default();
        let answer = answers
            .iter()
            .find(|a| a.get("question_id").and_then(Value::as_str) == Some(qid));

        let mut parts: Vec<String> = Vec::new();
        if let Some(a) = answer {
            if let Some(selected) = a.get("selected").and_then(Value::as_array) {
                for v in selected {
                    if let Some(vs) = v.as_str() {
                        let label = options
                            .iter()
                            .find(|o| {
                                o.get("value")
                                    .and_then(Value::as_str)
                                    .map(|s| s.trim() == vs.trim())
                                    .unwrap_or(false)
                            })
                            .and_then(|o| o.get("label").and_then(Value::as_str))
                            .unwrap_or(vs);
                        parts.push(label.to_string());
                    }
                }
            }
            if let Some(other) = a
                .get("other_text")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
            {
                parts.push(format!("기타: {other}"));
            }
        }
        if parts.is_empty() {
            parts.push("(응답 없음)".to_string());
        }
        lines.push(format!("- {header}: {}", parts.join(", ")));
    }
    lines.join("\n")
}

/// `POST /api/threads/<id>/interactions`
fn handle_interaction_create(state: &ServerState, thread_id: &str, body: &Value) -> HttpResponse {
    let questions = body.get("questions").cloned().unwrap_or(Value::Null);
    if let Err(e) = db::validate_interaction_questions(&questions) {
        return db_err_response(e);
    }
    let timeout_sec = match body.get("timeout_sec") {
        None | Some(Value::Null) => db::INTERACTION_TIMEOUT_DEFAULT_SEC,
        Some(v) => match v.as_i64() {
            Some(n) => n,
            None => {
                return HttpResponse::json(
                    400,
                    json!({"error": "timeout_sec must be an integer."}),
                );
            }
        },
    };
    let kind = body
        .get("kind")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let task_id = body
        .get("task_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let created_by = body
        .get("created_by")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let payload_json = serde_json::to_string(&json!({"questions": questions}))
        .unwrap_or_else(|_| "{}".to_string());

    let created = {
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        match db::create_thread_interaction(
            &conn,
            thread_id,
            task_id.as_deref(),
            kind.as_deref(),
            &payload_json,
            created_by.as_deref(),
            timeout_sec,
        ) {
            Ok(c) => c,
            Err(e) => return db_err_response(e),
        }
    };
    state.publish(
        "interaction_created",
        Some(json!({
            "interaction_id": created.get("interaction_id").cloned().unwrap_or(Value::Null),
            "thread_id": thread_id,
        })),
    );
    HttpResponse::json(201, json!({"interaction": created}))
}

/// `POST /api/interactions/<id>/answer`
fn handle_interaction_answer(
    state: &ServerState,
    interaction_id: &str,
    body: &Value,
) -> HttpResponse {
    let answered_by = body
        .get("answered_by")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("human")
        .to_string();
    let mode = match body_mode_field(body) {
        Ok(m) => m,
        Err(resp) => return resp,
    };
    let notify = match body_bool_field(body, "notify_last_agent") {
        Ok(opt) => opt.unwrap_or(true),
        Err(resp) => return resp,
    };
    let answers = match body.get("answers") {
        Some(v @ Value::Array(_)) => v.clone(),
        _ => {
            return HttpResponse::json(
                400,
                json!({"error": "answers must be an array of {question_id, selected, other_text?} objects."}),
            );
        }
    };
    let answers_json = serde_json::to_string(&answers).unwrap_or_else(|_| "[]".to_string());

    let (interaction, thread_id, comment, summary, peer) = {
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        let interaction =
            match db::answer_thread_interaction(&conn, interaction_id, &answers_json, &answered_by, db::now_ms()) {
                Ok(v) => v,
                Err(e) => return db_err_response(e),
            };
        let thread_id = interaction
            .get("thread_id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let summary = format_interaction_answer_comment(&interaction, &answered_by);
        let comment = match db::add_thread_comment(&conn, &thread_id, &answered_by, &summary, None, None) {
            Ok(c) => c,
            Err(e) => return db_err_response(e),
        };
        let peer = if notify {
            db::find_last_agent_peer_for_thread(&conn, &thread_id).ok().flatten()
        } else {
            None
        };
        (interaction, thread_id, comment, summary, peer)
    };

    state.publish(
        "thread_comment",
        Some(json!({"thread_id": thread_id})),
    );
    let woken_peer = if notify {
        attempt_agent_wake(
            state,
            "thread",
            &thread_id,
            peer,
            &mode,
            &summary,
            &answered_by,
        )
    } else {
        None
    };
    state.publish(
        "interaction_answered",
        Some(json!({
            "interaction_id": interaction_id,
            "thread_id": thread_id,
            "comment_id": comment.get("comment_id").cloned().unwrap_or(Value::Null),
            "woken_peer": woken_peer,
        })),
    );
    HttpResponse::json(
        200,
        json!({"interaction": interaction, "woken_peer": woken_peer}),
    )
}

/// `POST /api/interactions/<id>/dismiss`
fn handle_interaction_dismiss(
    state: &ServerState,
    interaction_id: &str,
    body: &Value,
) -> HttpResponse {
    let dismissed_by = body
        .get("dismissed_by")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("human")
        .to_string();
    let updated = {
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        match db::dismiss_thread_interaction(&conn, interaction_id, &dismissed_by, db::now_ms()) {
            Ok(v) => v,
            Err(e) => return db_err_response(e),
        }
    };
    state.publish(
        "interaction_dismissed",
        Some(json!({
            "interaction_id": interaction_id,
            "thread_id": updated.get("thread_id").cloned().unwrap_or(Value::Null),
        })),
    );
    HttpResponse::json(200, json!({"interaction": updated}))
}

/// `POST /api/threads/bulk-reply`
fn handle_threads_bulk_reply(state: &ServerState, body: &Value) -> HttpResponse {
    let Some(raw_ids) = body.get("thread_ids").and_then(Value::as_array) else {
        return HttpResponse::json(
            400,
            json!({"error": "thread_ids must be a non-empty array of thread ids."}),
        );
    };
    if raw_ids.is_empty() {
        return HttpResponse::json(
            400,
            json!({"error": "thread_ids must contain at least one thread id."}),
        );
    }
    if raw_ids.len() > 50 {
        return HttpResponse::json(
            400,
            json!({"error": "thread_ids is capped at 50 threads per call."}),
        );
    }
    let mut ordered_ids: Vec<String> = Vec::with_capacity(raw_ids.len());
    for v in raw_ids {
        match v.as_str() {
            Some(s) if !s.trim().is_empty() => ordered_ids.push(s.trim().to_string()),
            _ => {
                return HttpResponse::json(
                    400,
                    json!({"error": "thread_ids must contain non-empty string ids."}),
                );
            }
        }
    }
    let reply_body = body.get("body").and_then(Value::as_str).unwrap_or("");
    if reply_body.trim().is_empty() {
        return HttpResponse::json(400, json!({"error": "body is required."}));
    }
    if reply_body.len() > 16_384 {
        return HttpResponse::json(400, json!({"error": "body must be <= 16384 bytes."}));
    }
    let author = body
        .get("author")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("human")
        .to_string();
    let mode = match body_mode_field(body) {
        Ok(m) => m,
        Err(resp) => return resp,
    };
    let notify = match body_bool_field(body, "notify_last_agent") {
        Ok(opt) => opt.unwrap_or(true),
        Err(resp) => return resp,
    };

    // Deduplicate thread ids while preserving first-seen order.
    let mut seen: HashSet<String> = HashSet::new();
    let mut unique_ids: Vec<String> = Vec::with_capacity(ordered_ids.len());
    for tid in ordered_ids {
        if seen.insert(tid.clone()) {
            unique_ids.push(tid);
        }
    }

    let mut delivered: Vec<Value> = Vec::new();
    let mut failed: Vec<Value> = Vec::new();
    for tid in &unique_ids {
        // Comment write + peer resolution happen under the DB lock; the
        // broker wake runs outside it so one slow peer never blocks writes.
        let outcome = {
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            match db::add_thread_comment(&conn, tid, &author, reply_body, None, None) {
                Ok(comment) => {
                    let peer = if notify {
                        db::find_last_agent_peer_for_thread(&conn, tid).ok().flatten()
                    } else {
                        None
                    };
                    Ok((comment, peer))
                }
                Err(e) => Err(e.to_string()),
            }
        };
        match outcome {
            Ok((comment, peer)) => {
                let woken_peer = if notify {
                    attempt_agent_wake(state, "thread", tid, peer, &mode, reply_body, &author)
                } else {
                    None
                };
                delivered.push(json!({
                    "thread_id": tid,
                    "comment_id": comment.get("comment_id").cloned().unwrap_or(Value::Null),
                    "woken_peer": woken_peer,
                }));
            }
            Err(error) => {
                failed.push(json!({"thread_id": tid, "error": error}));
            }
        }
    }

    let total = delivered.len() + failed.len();
    state.publish(
        "threads_bulk_reply",
        Some(json!({
            "delivered": delivered.len(),
            "failed": failed.len(),
            "mode": mode.clone(),
            "total": total,
        })),
    );
    HttpResponse::json(
        200,
        json!({
            "delivered": delivered,
            "failed": failed,
            "mode": mode,
            "total": total,
        }),
    )
}

fn seed_summary(conn: &Connection) -> Value {
    let count = |table: &str| -> i64 {
        conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
            .unwrap_or(0)
    };
    json!({
        "seeded": true,
        "projects": count("projects"),
        "milestones": count("milestones"),
        "devices": count("devices"),
        "members": count("members"),
        "areas": count("areas"),
        "tasks": count("tasks"),
        "threads": count("threads"),
    })
}

fn handle_patch(req: &HttpRequest, state: &ServerState) -> HttpResponse {
    let path = req.path.as_str();
    let parts = path_segments(path);

    let body = match parse_json_object(req) {
        Ok(b) => b,
        Err(resp) => return resp,
    };

    // PATCH /api/projects/<project_id>
    if parts.len() == 3 && parts[0] == "api" && parts[1] == "projects" {
        let project_id = parts[2];
        let updated = {
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            match db::update_project(&conn, project_id, &body) {
                Ok(u) => u,
                Err(e) => return db_err_response(e),
            }
        };
        state.publish("project_updated", Some(json!({"project_id": project_id})));
        return HttpResponse::json(200, json!({"project": updated}));
    }

    // PATCH /api/milestones/<milestone_id>
    if parts.len() == 3 && parts[0] == "api" && parts[1] == "milestones" {
        let milestone_id = parts[2];
        let updated = {
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            match db::update_milestone(&conn, milestone_id, &body) {
                Ok(u) => u,
                Err(e) => return db_err_response(e),
            }
        };
        state.publish("milestone_updated", Some(json!({"milestone_id": milestone_id})));
        return HttpResponse::json(200, updated);
    }

    // PATCH /api/threads/<thread_id>
    if parts.len() == 3 && parts[0] == "api" && parts[1] == "threads" {
        let thread_id = parts[2];
        let updated = {
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            match db::update_thread(&conn, thread_id, &body) {
                Ok(u) => u,
                Err(e) => return db_err_response(e),
            }
        };
        state.publish("thread_updated", Some(json!({"thread_id": thread_id})));
        return HttpResponse::json(200, updated);
    }

    // PATCH /api/areas/<area_id>
    if parts.len() == 3 && parts[0] == "api" && parts[1] == "areas" {
        let area_id = parts[2];
        let updated = {
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            match db::update_area(&conn, area_id, &body) {
                Ok(u) => u,
                Err(e) => return db_err_response(e),
            }
        };
        state.publish("area_updated", Some(json!({"area_id": area_id})));
        return HttpResponse::json(200, updated);
    }

    // PATCH /api/tasks/<task_id>
    if parts.len() == 3 && parts[0] == "api" && parts[1] == "tasks" {
        let task_id = parts[2];
        let actor = body
            .get("actor")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or("human");
        let updated = {
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            match db::update_task(&conn, task_id, &body, actor) {
                Ok(u) => u,
                Err(e) => return db_err_response(e),
            }
        };
        state.publish("task_updated", Some(json!({"task_id": task_id})));
        return HttpResponse::json(200, updated);
    }

    HttpResponse::json(404, json!({"error": format!("Not found: {path}")}))
}

fn handle_delete(req: &HttpRequest, state: &ServerState) -> HttpResponse {
    let path = req.path.as_str();
    let parts = path_segments(path);

    // DELETE /api/projects/<project_id>?hard=1
    if parts.len() == 3 && parts[0] == "api" && parts[1] == "projects" {
        let project_id = parts[2];
        let hard = parse_bool_query(req, "hard");
        let result = {
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            match db::archive_project(&conn, project_id, hard) {
                Ok(r) => r,
                Err(e) => return db_err_response(e),
            }
        };
        state.publish(
            if hard {
                "project_deleted"
            } else {
                "project_archived"
            },
            Some(json!({"project_id": project_id, "hard": hard})),
        );
        return HttpResponse::json(200, result);
    }

    // DELETE /api/devices/<host_id>?purge=1|true
    if parts.len() == 3 && parts[0] == "api" && parts[1] == "devices" {
        return unregister_device_response(req, state, parts[2]);
    }

    // DELETE /api/projects/<id>/members/<peer_id> (UXI-R02)
    if parts.len() == 5
        && parts[0] == "api"
        && parts[1] == "projects"
        && parts[3] == "members"
    {
        let (project_id, peer_id) = (parts[2], parts[4]);
        let result = {
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            match db::delete_project_member(&conn, project_id, peer_id) {
                Ok(r) => r,
                Err(e) => return db_err_response(e),
            }
        };
        state.publish(
            "team_update",
            Some(json!({
                "project_id": project_id,
                "peer_id": peer_id,
                "change": "project_members",
            })),
        );
        return HttpResponse::json(200, result);
    }

    HttpResponse::json(404, json!({"error": format!("Not found: {path}")}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::AuthMode;
    use std::io::{BufRead, BufReader, Write};
    use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

    fn start_test_server(seed: bool) -> (ServerHandle, PathBuf) {
        start_test_server_with_auth(seed, AuthConfig::default())
    }

    fn start_test_server_with_auth(seed: bool, auth: AuthConfig) -> (ServerHandle, PathBuf) {
        let id = TEST_COUNTER.fetch_add(1, AtomicOrdering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "teamd_r5_test_{}_{}",
            std::process::id(),
            id
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("teamd.db");
        let evidence_dir = dir.join("evidence");

        let config = ServerConfig {
            host: "127.0.0.1".to_string(),
            port: 0,
            db_path,
            seed,
            evidence_dir,
            web_dir: None,
            github_token: None,
            broker_url: None,
            broker_token: None,
            watchdog_sec: 0,
            require_cross_device: false,
            sse_keepalive_sec: 2,
            auth,
            relay_url: None,
            relay_key_file: None,
        };
        let server = TeamServer::bind(config).expect("bind test server");
        (server.serve_in_background(), dir)
    }

    fn http_json(
        method: &str,
        url: &str,
        body: Option<Value>,
        bearer: Option<&str>,
    ) -> (u16, Value) {
        let mut req = ureq::request(method, url).set("Accept", "application/json");
        if let Some(tok) = bearer {
            req = req.set("Authorization", &format!("Bearer {tok}"));
        }
        let resp = match body {
            Some(b) => req.send_json(b),
            None => req.call(),
        };
        match resp {
            Ok(r) => {
                let status = r.status();
                let val: Value = r.into_json().unwrap_or(Value::Null);
                (status, val)
            }
            Err(ureq::Error::Status(status, r)) => {
                let val: Value = r.into_json().unwrap_or(Value::Null);
                (status, val)
            }
            Err(e) => panic!("HTTP {method} {url} failed: {e}"),
        }
    }

    #[test]
    fn thread_comment_notify_wake_alias_reports_attempted_peer() {
        let (handle, dir) = start_test_server(true);
        let base = format!("http://{}", handle.addr());

        let (s, comment) = http_json(
            "POST",
            &format!("{base}/api/threads/THR-03/comments"),
            Some(json!({
                "body": "별칭 wake 요청",
                "author": "human",
                "notify_wake": true,
                "mode": "steer"
            })),
            None,
        );
        assert_eq!(s, 201, "notify_wake comment failed: {comment:?}");
        assert_eq!(comment["wake_attempted_peer"], json!("a1-coder"));
        assert!(comment.get("woken_peer").is_some());
        assert!(comment["woken_peer"].is_null());

        let (s, legacy) = http_json(
            "POST",
            &format!("{base}/api/threads/THR-03/comments"),
            Some(json!({
                "body": "기존 wake 요청",
                "author": "human",
                "notify_last_agent": true,
                "mode": "steer"
            })),
            None,
        );
        assert_eq!(s, 201, "notify_last_agent comment failed: {legacy:?}");
        assert_eq!(legacy["wake_attempted_peer"], json!("a1-coder"));
        assert!(legacy.get("woken_peer").is_some());
        assert!(legacy["woken_peer"].is_null());

        handle.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn embedded_html_health_and_seeded_get_endpoints() {
        let (handle, dir) = start_test_server(true);
        let base = format!("http://{}", handle.addr());

        // GET / and /web/team.html serve embedded HTML
        for path in ["/", "/team.html", "/web/team.html"] {
            let resp = ureq::get(&format!("{base}{path}")).call().expect("GET html");
            assert_eq!(resp.status(), 200);
            assert!(resp
                .header("Content-Type")
                .unwrap_or("")
                .starts_with("text/html"));
            let html = resp.into_string().unwrap();
            assert!(
                html.contains("peers-team"),
                "expected embedded team.html to contain 'peers-team'"
            );
        }

        // GET /health
        let (status, health) = http_json("GET", &format!("{base}/health"), None, None);
        assert_eq!(status, 200);
        assert_eq!(health["ok"], true);
        assert_eq!(health["engine"], "rust");
        assert_eq!(health["version"], teamd_core::VERSION);

        // GET all primary read endpoints
        let (s, overview) = http_json("GET", &format!("{base}/api/team/overview"), None, None);
        assert_eq!(s, 200);
        assert!(overview.get("projects").is_some());
        assert!(overview.get("kpi").is_some());

        let (s, projects) = http_json("GET", &format!("{base}/api/projects"), None, None);
        assert_eq!(s, 200);
        assert!(!projects["projects"].as_array().unwrap().is_empty());

        let (s, wbs) = http_json("GET", &format!("{base}/api/wbs"), None, None);
        assert_eq!(s, 200);
        assert!(wbs.get("milestones").is_some());

        let (s, inflight_data) = http_json("GET", &format!("{base}/api/inflight"), None, None);
        assert_eq!(s, 200);
        assert!(inflight_data.get("sections").is_some());

        let (s, tasks) = http_json("GET", &format!("{base}/api/tasks"), None, None);
        assert_eq!(s, 200);
        let task_list = tasks["tasks"].as_array().unwrap();
        assert!(!task_list.is_empty());
        let first_task_id = task_list[0]["task_id"].as_str().unwrap();

        let (s, task_detail) =
            http_json("GET", &format!("{base}/api/tasks/{first_task_id}"), None, None);
        assert_eq!(s, 200);
        assert_eq!(task_detail["task_id"], first_task_id);

        let (s, areas) = http_json("GET", &format!("{base}/api/areas"), None, None);
        assert_eq!(s, 200);
        assert!(!areas["areas"].as_array().unwrap().is_empty());

        let (s, inbox) = http_json("GET", &format!("{base}/api/inbox"), None, None);
        assert_eq!(s, 200);
        assert!(inbox.get("items").is_some());
        assert!(inbox.get("total").is_some());

        let (s, threads) = http_json("GET", &format!("{base}/api/threads"), None, None);
        assert_eq!(s, 200);
        assert!(!threads["threads"].as_array().unwrap().is_empty());

        let (s, devices) = http_json("GET", &format!("{base}/api/devices"), None, None);
        assert_eq!(s, 200);
        assert!(!devices["devices"].as_array().unwrap().is_empty());

        handle.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn full_crud_device_heartbeat_and_evidence_lifecycle() {
        let (handle, dir) = start_test_server(true);
        let base = format!("http://{}", handle.addr());

        // 1. Project CRUD: POST -> PATCH -> DELETE
        let (s, created_proj) = http_json(
            "POST",
            &format!("{base}/api/projects"),
            Some(json!({
                "project_id": "r5-proj",
                "repo": "insightflo/r5-proj",
                "default_branch": "main"
            })),
            None,
        );
        assert_eq!(s, 201);
        assert_eq!(created_proj["project"]["project_id"], "r5-proj");

        let (s, patched_proj) = http_json(
            "PATCH",
            &format!("{base}/api/projects/r5-proj"),
            Some(json!({"drift_warn_n": 30})),
            None,
        );
        assert_eq!(s, 200);
        assert_eq!(patched_proj["project"]["drift_warn_n"], 30);

        let (s, archived) = http_json(
            "DELETE",
            &format!("{base}/api/projects/r5-proj"),
            None,
            None,
        );
        assert_eq!(s, 200);
        assert_eq!(archived["archived"], true);

        // 2. Task CRUD: POST -> PATCH -> assign -> transition
        let (s, created_task) = http_json(
            "POST",
            &format!("{base}/api/tasks"),
            Some(json!({
                "project_id": "peers-bridge",
                "area_id": "api",
                "title": "R5 통합 테스트 작업",
                "priority": "P1"
            })),
            None,
        );
        assert_eq!(s, 201);
        let task_id = created_task["task_id"].as_str().unwrap().to_string();

        let (s, patched_task) = http_json(
            "PATCH",
            &format!("{base}/api/tasks/{task_id}"),
            Some(json!({"priority": "P0"})),
            None,
        );
        assert_eq!(s, 200);
        assert_eq!(patched_task["priority"], "P0");

        let (s, assigned) = http_json(
            "POST",
            &format!("{base}/api/tasks/{task_id}/assign"),
            Some(json!({
                "assignee_id": "a1-coder",
                "broker_msg_id": 777
            })),
            None,
        );
        assert_eq!(s, 200);
        assert_eq!(assigned["status"], "dispatched");
        assert_eq!(assigned["assignee_id"], "a1-coder");

        let (s, transitioned) = http_json(
            "POST",
            &format!("{base}/api/tasks/{task_id}/transition"),
            Some(json!({"status": "running", "actor": "a1-coder"})),
            None,
        );
        assert_eq!(s, 200);
        assert_eq!(transitioned["status"], "running");

        // 3. Device creation -> Heartbeat (401 without Bearer, 200 with Bearer)
        let (s, dev) = http_json(
            "POST",
            &format!("{base}/api/devices"),
            Some(json!({
                "host_id": "r5-worker",
                "display_name": "R5 Worker",
                "tailscale_ip": "100.64.0.99"
            })),
            None,
        );
        assert_eq!(s, 201);
        let token = dev["token"].as_str().unwrap().to_string();
        assert!(!token.is_empty());

        let (s, _) = http_json(
            "POST",
            &format!("{base}/heartbeat"),
            Some(json!({"task_id": task_id})),
            None,
        );
        assert_eq!(s, 401);

        let (s, hb) = http_json(
            "POST",
            &format!("{base}/heartbeat"),
            Some(json!({"task_id": task_id, "phase": "coding"})),
            Some(&token),
        );
        assert_eq!(s, 200);
        assert_eq!(hb["status"], "running");

        // 4. Evidence ingestion (422 missing merge_danger, 200 valid)
        let (s, rejected) = http_json(
            "POST",
            &format!("{base}/evidence"),
            Some(json!({
                "task_id": task_id,
                "idempotency_key": "r5-ev-reject-1",
                "fork_id": "fork-r5-1",
                "verdict": {
                    "decision": "pass",
                    "target_head": "def5678",
                    "producer_model": "gemini-2.5-pro"
                }
            })),
            Some(&token),
        );
        assert_eq!(s, 422);
        assert_eq!(rejected["valid"], false);
        assert_eq!(rejected["reject_reason"], "missing_or_invalid_merge_danger");

        let (s, accepted) = http_json(
            "POST",
            &format!("{base}/evidence"),
            Some(json!({
                "task_id": task_id,
                "idempotency_key": "r5-ev-accept-1",
                "fork_id": "fork-r5-2",
                "verdict": {
                    "decision": "pass",
                    "target_head": "def5678",
                    "producer_model": "gemini-2.5-pro",
                    "checked_commands": ["cargo test --workspace"],
                    "artifacts": ["target/test-report.json"],
                    "merge_danger": {
                        "door": "two-way",
                        "blast_radius": "Isolated R5 server integration test"
                    }
                }
            })),
            Some(&token),
        );
        assert_eq!(s, 200, "unexpected evidence response: {accepted:?}");
        assert_eq!(accepted["valid"], true);

        handle.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cors_options_and_sse_stream_receive_broadcast() {
        let (handle, dir) = start_test_server(true);
        let addr = handle.addr();

        // OPTIONS /api/projects returns 204 with CORS headers including PATCH, DELETE
        let mut opt_conn = TcpStream::connect(addr).expect("connect OPTIONS");
        opt_conn
            .write_all(b"OPTIONS /api/projects HTTP/1.1\r\nHost: localhost\r\n\r\n")
            .unwrap();
        opt_conn.flush().unwrap();
        let mut opt_reader = BufReader::new(opt_conn);
        let mut header_block = String::new();
        loop {
            let mut line = String::new();
            let n = opt_reader.read_line(&mut line).unwrap();
            if n == 0 || line == "\r\n" {
                break;
            }
            header_block.push_str(&line);
        }
        assert!(header_block.starts_with("HTTP/1.1 204 No Content\r\n"));
        assert!(header_block.contains("Access-Control-Allow-Origin: *\r\n"));
        assert!(header_block.contains("PATCH"));
        assert!(header_block.contains("DELETE"));

        // GET /api/team/stream returns text/event-stream and receives mutation broadcast
        let mut sse_conn = TcpStream::connect(addr).expect("connect SSE");
        sse_conn
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        sse_conn
            .write_all(b"GET /api/team/stream HTTP/1.1\r\nHost: localhost\r\n\r\n")
            .unwrap();
        sse_conn.flush().unwrap();

        let mut reader = BufReader::new(sse_conn);
        let mut saw_ct = false;
        let mut saw_connected = false;
        for _ in 0..30 {
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            if line.to_ascii_lowercase().contains("text/event-stream") {
                saw_ct = true;
            }
            if line == ": connected\n" {
                saw_connected = true;
                break;
            }
        }
        assert!(saw_ct, "expected text/event-stream header");
        assert!(saw_connected, "expected initial ': connected' SSE comment");

        // Trigger a mutation to verify live SSE delivery
        let base = format!("http://{addr}");
        let (s, _) = http_json(
            "POST",
            &format!("{base}/api/projects"),
            Some(json!({"project_id": "sse-proj", "repo": "insightflo/sse-proj"})),
            None,
        );
        assert_eq!(s, 201);

        let mut data_line = String::new();
        for _ in 0..15 {
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            if line.starts_with("data:") {
                data_line = line;
                break;
            }
        }
        let payload: Value =
            serde_json::from_str(data_line.trim_start_matches("data:").trim()).unwrap();
        assert_eq!(payload["reason"], "project_created");
        assert_eq!(payload["project_id"], "sse-proj");

        drop(reader);
        handle.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn web_dir_override_serves_custom_html() {
        let id = TEST_COUNTER.fetch_add(1, AtomicOrdering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "teamd_r5_webdir_{}_{}",
            std::process::id(),
            id
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let custom_web = dir.join("web");
        std::fs::create_dir_all(&custom_web).unwrap();
        std::fs::write(custom_web.join("team.html"), "<html>override-ui</html>").unwrap();

        let config = ServerConfig {
            host: "127.0.0.1".to_string(),
            port: 0,
            db_path: dir.join("teamd.db"),
            seed: false,
            evidence_dir: dir.join("evidence"),
            web_dir: Some(custom_web),
            watchdog_sec: 0,
            ..ServerConfig::default()
        };
        let handle = TeamServer::bind(config)
            .expect("bind override server")
            .serve_in_background();
        let resp = ureq::get(&format!("http://{}/", handle.addr()))
            .call()
            .unwrap();
        assert_eq!(resp.status(), 200);
        assert_eq!(resp.into_string().unwrap(), "<html>override-ui</html>");

        handle.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn broker_sync_endpoint_unconfigured_configured_and_error() {
        // 1. Unconfigured broker_url -> 400 {"error": "broker_url not configured"}
        let (handle, dir) = start_test_server(false);
        let base = format!("http://{}", handle.addr());
        let (s, body) = http_json("POST", &format!("{base}/api/broker/sync"), None, None);
        assert_eq!(s, 400);
        assert_eq!(body["error"], "broker_url not configured");
        handle.shutdown();
        let _ = std::fs::remove_dir_all(&dir);

        // 2. Configured broker_url with Cloudflare-style /list-peers fallback -> 200 + SSE broadcast
        let mock_listener = TcpListener::bind("127.0.0.1:0").expect("bind mock broker");
        let mock_addr = mock_listener.local_addr().unwrap();
        mock_listener.set_nonblocking(true).unwrap();
        let mock_stop = Arc::new(AtomicBool::new(false));
        let mock_stop_bg = mock_stop.clone();
        let fail_mode = Arc::new(AtomicBool::new(false));
        let fail_bg = fail_mode.clone();

        let mock_thread = thread::spawn(move || {
            while !mock_stop_bg.load(Ordering::Relaxed) {
                match mock_listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                        if let Ok(req) = HttpRequest::parse(&mut stream) {
                            let resp = if fail_bg.load(Ordering::Relaxed) {
                                HttpResponse::json(503, json!({"error": "upstream unavailable"}))
                            } else if req.method == "POST" && req.path == "/list-peers" {
                                HttpResponse::json(
                                    200,
                                    json!({
                                        "peers": [
                                            {"id": "p-sync-1", "alias": "OpenBot-A1-Rep", "role": "coder", "status": "online"}
                                        ]
                                    }),
                                )
                            } else {
                                HttpResponse::html(302, b"<html>CF Access</html>")
                            };
                            let _ = resp.write_to(&mut stream);
                        }
                    }
                    Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(10));
                    }
                    Err(_) => break,
                }
            }
        });

        let id = TEST_COUNTER.fetch_add(1, AtomicOrdering::SeqCst);
        let dir2 = std::env::temp_dir().join(format!(
            "teamd_broker_sync_test_{}_{}",
            std::process::id(),
            id
        ));
        let _ = std::fs::remove_dir_all(&dir2);
        std::fs::create_dir_all(&dir2).unwrap();

        let config = ServerConfig {
            host: "127.0.0.1".to_string(),
            port: 0,
            db_path: dir2.join("teamd.db"),
            seed: false,
            evidence_dir: dir2.join("evidence"),
            broker_url: Some(format!("http://{mock_addr}")),
            broker_token: Some("Bearer live-tok".to_string()),
            watchdog_sec: 0,
            ..ServerConfig::default()
        };
        let handle2 = TeamServer::bind(config)
            .expect("bind broker-configured server")
            .serve_in_background();
        let base2 = format!("http://{}", handle2.addr());

        let (s, synced) = http_json("POST", &format!("{base2}/api/broker/sync"), None, None);
        assert_eq!(s, 200, "unexpected sync response: {synced:?}");
        assert_eq!(synced["hosts_synced"], 1);
        assert_eq!(synced["members_synced"], 1);
        assert_eq!(synced["total_peers"], 1);

        let (s, devices) = http_json("GET", &format!("{base2}/api/devices"), None, None);
        assert_eq!(s, 200);
        assert_eq!(devices["devices"][0]["host_id"], "openbot-a1");

        // 3. Broker upstream error -> 502
        fail_mode.store(true, Ordering::Relaxed);
        let (s, err_body) = http_json("POST", &format!("{base2}/api/broker/sync"), None, None);
        assert_eq!(s, 502);
        assert!(err_body["error"].as_str().unwrap_or("").contains("503"));

        mock_stop.store(true, Ordering::Relaxed);
        let _ = mock_thread.join();
        handle2.shutdown();
        let _ = std::fs::remove_dir_all(&dir2);
    }

    #[test]
    fn device_onboarding_installer_enroll_heartbeat_and_unregister_flow() {
        let (handle, dir) = start_test_server(true);
        let base = format!("http://{}", handle.addr());

        // Pick an existing seeded task_id for heartbeat verification.
        let (s, tasks) = http_json("GET", &format!("{base}/api/tasks"), None, None);
        assert_eq!(s, 200);
        let task_id = tasks["tasks"][0]["task_id"].as_str().unwrap().to_string();

        // 1. POST /api/devices/enroll-token (macOS)
        let (s, tok_resp) = http_json(
            "POST",
            &format!("{base}/api/devices/enroll-token"),
            Some(json!({
                "os": "macos",
                "display_name": "Studio Mac",
                "teamd_url": base,
                "ttl_sec": 1800
            })),
            None,
        );
        assert_eq!(s, 201, "enroll-token failed: {tok_resp:?}");
        let code = tok_resp["code"].as_str().unwrap().to_string();
        assert!(code.starts_with("enr_"));
        assert_eq!(tok_resp["os"], "macos");
        assert_eq!(tok_resp["display_name"], "Studio Mac");
        let installer_url = tok_resp["installer_url"].as_str().unwrap().to_string();
        assert!(installer_url.starts_with("/api/devices/installer?os=macos&code="));
        let one_liner = tok_resp["one_liner"].as_str().unwrap();
        assert!(one_liner.starts_with("curl -fsSL \""));
        assert!(one_liner.ends_with("\" | bash"));

        // 2. GET /api/devices/installer (validates non-destructively + attachment header)
        let inst_resp = ureq::get(&format!("{base}{installer_url}"))
            .call()
            .expect("GET installer");
        assert_eq!(inst_resp.status(), 200);
        assert_eq!(
            inst_resp.header("Content-Type").unwrap_or(""),
            "text/plain; charset=utf-8"
        );
        assert_eq!(
            inst_resp.header("Content-Disposition").unwrap_or(""),
            "attachment; filename=\"install-peers-reporter-macos.sh\""
        );
        let script = inst_resp.into_string().unwrap();
        assert!(script.contains(&code));
        assert!(script.contains("/api/devices/enroll"));
        assert!(script.contains("si.insightflo.peers-team-reporter.plist"));

        // Invalid code returns 404 JSON
        let (s, _) = http_json(
            "GET",
            &format!("{base}/api/devices/installer?os=macos&code=enr_invalid"),
            None,
            None,
        );
        assert_eq!(s, 404);

        // 3. POST /api/devices/enroll (201 + token)
        let (s, enrolled) = http_json(
            "POST",
            &format!("{base}/api/devices/enroll"),
            Some(json!({
                "code": code,
                "host_id": "studio-mac-01",
                "tailscale_ip": "100.64.9.10",
                "peer_id": "studio-mac-01-reporter",
                "role": "reporter"
            })),
            None,
        );
        assert_eq!(s, 201, "enroll failed: {enrolled:?}");
        assert_eq!(enrolled["ok"], true);
        assert_eq!(enrolled["host_id"], "studio-mac-01");
        assert_eq!(enrolled["display_name"], "Studio Mac");
        assert_eq!(enrolled["status"], "active");
        let device_token = enrolled["token"].as_str().unwrap().to_string();
        assert!(!device_token.is_empty());

        // 4. Replay POST /api/devices/enroll -> 409 Conflict
        let (s, conflict) = http_json(
            "POST",
            &format!("{base}/api/devices/enroll"),
            Some(json!({
                "code": code,
                "host_id": "studio-mac-02"
            })),
            None,
        );
        assert_eq!(s, 409, "expected 409 replay conflict, got {conflict:?}");

        // Used code on GET /api/devices/installer -> 409 Conflict
        let (s, _) = http_json("GET", &format!("{base}{installer_url}"), None, None);
        assert_eq!(s, 409);

        // 5. POST /heartbeat with issued token -> 200
        let (s, hb) = http_json(
            "POST",
            &format!("{base}/heartbeat"),
            Some(json!({"task_id": task_id, "phase": "coding"})),
            Some(&device_token),
        );
        assert_eq!(s, 200, "heartbeat failed: {hb:?}");

        // 6. DELETE /api/devices/<host_id> -> 200 (revoked)
        let (s, del_res) = http_json(
            "DELETE",
            &format!("{base}/api/devices/studio-mac-01"),
            None,
            None,
        );
        assert_eq!(s, 200, "delete failed: {del_res:?}");
        assert_eq!(del_res["ok"], true);
        assert_eq!(del_res["status"], "revoked");
        assert_eq!(del_res["purged"], false);

        // 7. POST /heartbeat with revoked token -> 401
        let (s, _) = http_json(
            "POST",
            &format!("{base}/heartbeat"),
            Some(json!({"task_id": task_id, "phase": "coding"})),
            Some(&device_token),
        );
        assert_eq!(s, 401);

        // 8. POST /api/devices/<host_id>/revoke?purge=1 -> 200 (deleted)
        let (s, purge_res) = http_json(
            "POST",
            &format!("{base}/api/devices/studio-mac-01/revoke?purge=1"),
            Some(json!({})),
            None,
        );
        assert_eq!(s, 200, "purge revoke failed: {purge_res:?}");
        assert_eq!(purge_res["purged"], true);
        assert_eq!(purge_res["status"], "deleted");

        // Unknown host_id -> 404
        let (s, _) = http_json(
            "DELETE",
            &format!("{base}/api/devices/studio-mac-01"),
            None,
            None,
        );
        assert_eq!(s, 404);

        // 9. GET /api/devices/uninstaller for macos, linux, windows
        for (os, expected_file, expected_snippet) in [
            (
                "macos",
                "uninstall-peers-reporter-macos.sh",
                "si.insightflo.peers-team-reporter.plist",
            ),
            (
                "linux",
                "uninstall-peers-reporter-linux.sh",
                "peers-team-reporter.service",
            ),
            (
                "windows",
                "uninstall-peers-reporter-windows.ps1",
                "PeersTeamReporter",
            ),
        ] {
            let uninst = ureq::get(&format!(
                "{base}/api/devices/uninstaller?os={os}&host_id=studio-mac-01"
            ))
            .call()
            .expect("GET uninstaller");
            assert_eq!(uninst.status(), 200);
            assert_eq!(
                uninst.header("Content-Type").unwrap_or(""),
                "text/plain; charset=utf-8"
            );
            assert_eq!(
                uninst.header("Content-Disposition").unwrap_or(""),
                format!("attachment; filename=\"{expected_file}\"")
            );
            let body = uninst.into_string().unwrap();
            assert!(body.contains(expected_snippet));
            assert!(body.contains("studio-mac-01"));
        }

        // Windows & Linux enroll-token one-liner formats
        let (s, win_tok) = http_json(
            "POST",
            &format!("{base}/api/devices/enroll-token"),
            Some(json!({"os": "windows", "display_name": "Win GPU"})),
            None,
        );
        assert_eq!(s, 201);
        assert!(win_tok["one_liner"].as_str().unwrap().starts_with("irm \""));
        assert!(win_tok["one_liner"].as_str().unwrap().ends_with("\" | iex"));

        let win_inst = ureq::get(&format!("{base}{}", win_tok["installer_url"].as_str().unwrap()))
            .call()
            .expect("GET windows installer");
        assert_eq!(win_inst.status(), 200);
        assert_eq!(
            win_inst.header("Content-Disposition").unwrap_or(""),
            "attachment; filename=\"install-peers-reporter-windows.ps1\""
        );
        assert!(win_inst.into_string().unwrap().contains("PeersTeamReporter"));

        let (s, lin_tok) = http_json(
            "POST",
            &format!("{base}/api/devices/enroll-token"),
            Some(json!({"os": "linux", "display_name": "Linux CI"})),
            None,
        );
        assert_eq!(s, 201);
        let lin_inst = ureq::get(&format!("{base}{}", lin_tok["installer_url"].as_str().unwrap()))
            .call()
            .expect("GET linux installer");
        assert_eq!(lin_inst.status(), 200);
        assert_eq!(
            lin_inst.header("Content-Disposition").unwrap_or(""),
            "attachment; filename=\"install-peers-reporter-linux.sh\""
        );
        assert!(lin_inst
            .into_string()
            .unwrap()
            .contains("peers-team-reporter.service"));

        handle.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn http_json_with_headers(
        method: &str,
        url: &str,
        body: Option<Value>,
        headers: &[(&str, &str)],
    ) -> (u16, Option<String>, Value) {
        let mut req = ureq::request(method, url).set("Accept", "application/json");
        for (k, v) in headers {
            req = req.set(k, v);
        }
        let resp = match body {
            Some(b) => req.send_json(b),
            None => req.call(),
        };
        match resp {
            Ok(r) => {
                let status = r.status();
                let set_cookie = r.header("Set-Cookie").map(str::to_string);
                let val: Value = r.into_json().unwrap_or(Value::Null);
                (status, set_cookie, val)
            }
            Err(ureq::Error::Status(status, r)) => {
                let set_cookie = r.header("Set-Cookie").map(str::to_string);
                let val: Value = r.into_json().unwrap_or(Value::Null);
                (status, set_cookie, val)
            }
            Err(e) => panic!("HTTP {method} {url} failed: {e}"),
        }
    }

    fn make_cf_jwt(payload: &Value) -> String {
        let header = crate::auth::base64url_encode(br#"{"alg":"RS256","typ":"JWT"}"#);
        let body = crate::auth::base64url_encode(&serde_json::to_vec(payload).unwrap());
        let sig = crate::auth::base64url_encode(b"cf-test-sig");
        format!("{header}.{body}.{sig}")
    }

    #[test]
    fn dual_auth_both_mode_password_cloudflare_rate_limit_and_device_exemptions() {
        const JWK_1_JSON: &str = r#"{"keys":[{"kid":"kid-1","kty":"RSA","alg":"RS256","use":"sig","n":"jG_Q9o7AksfVPTfQ2suRe_pBTpxx5vaxITtVtqBJhtooGEOexmJrits48eP6y1EURHrEAd2iX9GATeEnYQLOvq60kDHCyleMQAfBYZjafcGwftKgzOS7OM-iVGflgpSw0bWbWDYsykYRy-nUzSw9YpGFG2ULHamTDhC1sx0GSsc5Wu4DQjLsxYz0_uJ6wgLztBZHv4VY38Y0qm5s7uXLg6MawtnfhoqAiuTcx4xUTNdafTdVGJdjEDe1kGdFXHVwr8QLV3Ra6ISgkP8HnQ6-ubQnggNowq9P_xEB3Q4aNR5Py9P2OkNXAfph7JIBkLsd21nbeOqD1pF8jUGnHabjYw","e":"AQAB"}]}"#;
        const JWT_VALID_K1_STR_AUD: &str = "eyJhbGciOiJSUzI1NiIsImtpZCI6ImtpZC0xIiwidHlwIjoiSldUIn0.eyJpc3MiOiJodHRwczovL2V4YW1wbGUtdGVhbS5jbG91ZGZsYXJlYWNjZXNzLmNvbS8iLCJhdWQiOiJhdWQtdGFnLTEyMzQ1Njc4OTAiLCJlbWFpbCI6Ik93bmVyQEV4YW1wbGUuQ09NIiwiaWF0IjoxNzk5OTk5OTQwLCJleHAiOjE4MDAwMDM2MDB9.V2sAyFGxrw_g60Xex1rFU1vUrwIe8lPMdfIg-qtqJvd7op5NQzzzkIWLPjl2fcWdSegNuVz90vZJBGyggSqgWu1xmF5KVgMx1IHaiSx8PJxH4siTYHqluXauCFwLc2DaIXepTcPQ1VlvvNjYoQxIuBvRxANyx8huV1I1FpxyMvtDn79V_2up0Qz8xeXberO7dITg_cXDj9NOBA_s_AGPx1sGXzoJx1E1wA7i49TjteHkQtESix8ZEINOk-_uojmzJ-bk1Mv8g201qcUqRl4dx7tsYUcyerhbaiBe4-0R59mgnCSF6I9As1MyLMfb5FGmsSR3SgjmoIp3v11j34TdHw";
        const JWT_WRONG_EMAIL: &str = "eyJhbGciOiJSUzI1NiIsImtpZCI6ImtpZC0xIiwidHlwIjoiSldUIn0.eyJpc3MiOiJodHRwczovL2V4YW1wbGUtdGVhbS5jbG91ZGZsYXJlYWNjZXNzLmNvbSIsImF1ZCI6WyJhdWQtdGFnLTEyMzQ1Njc4OTAiXSwiZW1haWwiOiJpbnRydWRlckBleGFtcGxlLmNvbSIsImlhdCI6MTc5OTk5OTk0MCwiZXhwIjoxODAwMDAzNjAwfQ.DkZwFZFe23UoEK97UH7wp3T9ENFKCQy6EsiQLpBQyelk_XrOLX3FmUCwD0ODzz2b1eSaxvum2U5ceOUAoPDTF6KQJFo89Cuxzn8Y0yq-7OK_Ausx5QdkeJN0aoIvZNuRG87uMbQ8KJ3eazC3VZaQcaoJb0rxduHFlTzR_6GqxWIPqKAnC5zu9SJSNKaTzOWmGZNAtYAi7T3FVVoe3QqK0_3wLqK5aKUyitO2c_ONJx6AqQ5q0e59DNGR6JIi8jT5C0lWZDbUULaW2_UWzQOhW2cds9yB2Ffmw0Zp3uSBDbzlC-Xo-J6pO1znW8_D6CNk9zv8b8lWuKRISf2GKNze-A";

        let test_domain = "example-team.cloudflareaccess.com";
        let jwks_url = format!("https://{test_domain}/cdn-cgi/access/certs");
        crate::auth::register_cf_jwks_verifier(
            test_domain,
            Arc::new(crate::auth::CfJwksVerifier::with_fetcher(
                jwks_url,
                Arc::new(|_| Ok(JWK_1_JSON.to_string())),
            )),
        )
        .expect("register mock jwks");

        let pw_hash = crate::auth::hash_password_with_iterations("correct-horse-battery", 1_000);
        let auth = AuthConfig {
            mode: AuthMode::Both,
            admin_user: "admin".to_string(),
            admin_password_hash: Some(pw_hash),
            session_secret: "test-session-secret-0123456789abcdef".to_string(),
            session_ttl_sec: 3600,
            cf_allowed_emails: vec!["owner@example.com".to_string()],
            cf_aud: Some("aud-tag-1234567890".to_string()),
            cf_team_domain: Some(test_domain.to_string()),
        };

        let (handle, dir) = start_test_server_with_auth(true, auth);
        let base = format!("http://{}", handle.addr());

        // 1. Unauthenticated protected endpoints -> 401 with auth metadata
        let (s, _, unauth) = http_json_with_headers("GET", &format!("{base}/api/projects"), None, &[]);
        assert_eq!(s, 401);
        assert_eq!(unauth["error"], "unauthorized");
        assert_eq!(unauth["auth_mode"], "both");
        assert_eq!(unauth["password_enabled"], true);
        assert_eq!(unauth["cloudflare_enabled"], true);

        // SSE stream also gated by human auth
        let (s_sse, _, _) =
            http_json_with_headers("GET", &format!("{base}/api/team/stream"), None, &[]);
        assert_eq!(s_sse, 401);

        // 2. Exempt paths (/health, /, /api/auth/me, /api/devices/uninstaller) return 200
        let (s, _, health) = http_json_with_headers("GET", &format!("{base}/health"), None, &[]);
        assert_eq!(s, 200);
        assert_eq!(health["ok"], true);

        let html_resp = ureq::get(&format!("{base}/")).call().expect("GET /");
        assert_eq!(html_resp.status(), 200);

        let (s, _, me_unauth) =
            http_json_with_headers("GET", &format!("{base}/api/auth/me"), None, &[]);
        assert_eq!(s, 200);
        assert_eq!(me_unauth["authenticated"], false);
        assert_eq!(me_unauth["auth_mode"], "both");
        assert_eq!(me_unauth["password_enabled"], true);
        assert_eq!(me_unauth["cloudflare_enabled"], true);
        assert!(me_unauth["user"].is_null());

        let uninst = ureq::get(&format!("{base}/api/devices/uninstaller?os=macos&host_id=mac1"))
            .call()
            .expect("GET uninstaller exempt");
        assert_eq!(uninst.status(), 200);

        // 3. POST /api/auth/login with wrong password -> 401
        let (s, set_cookie, _) = http_json_with_headers(
            "POST",
            &format!("{base}/api/auth/login"),
            Some(json!({"username": "admin", "password": "wrong-password"})),
            &[("X-Forwarded-For", "198.51.100.10")],
        );
        assert_eq!(s, 401);
        assert!(set_cookie.is_none());

        // 4. POST /api/auth/login with right password -> 200 + Set-Cookie
        let (s, set_cookie, login_res) = http_json_with_headers(
            "POST",
            &format!("{base}/api/auth/login"),
            Some(json!({"username": "admin", "password": "correct-horse-battery"})),
            &[("X-Forwarded-For", "198.51.100.10")],
        );
        assert_eq!(s, 200, "login failed: {login_res:?}");
        assert_eq!(login_res["ok"], true);
        assert_eq!(login_res["authenticated"], true);
        assert_eq!(login_res["user"], "admin");
        assert_eq!(login_res["provider"], "password");
        let raw_set_cookie = set_cookie.expect("expected Set-Cookie header");
        assert!(raw_set_cookie.starts_with("teamd_session="));
        assert!(raw_set_cookie.contains("HttpOnly"));
        let cookie_pair = raw_set_cookie.split(';').next().unwrap().to_string();

        // 5. Authenticated /api/projects and /api/auth/me with session Cookie -> 200
        let (s, _, projects) = http_json_with_headers(
            "GET",
            &format!("{base}/api/projects"),
            None,
            &[("Cookie", &cookie_pair)],
        );
        assert_eq!(s, 200);
        assert!(!projects["projects"].as_array().unwrap().is_empty());

        let (s, _, me_pw) = http_json_with_headers(
            "GET",
            &format!("{base}/api/auth/me"),
            None,
            &[("Cookie", &cookie_pair)],
        );
        assert_eq!(s, 200);
        assert_eq!(me_pw["authenticated"], true);
        assert_eq!(me_pw["user"], "admin");
        assert_eq!(me_pw["provider"], "password");

        // 6. POST /api/auth/logout clears cookie
        let (s, clear_cookie, logout_res) = http_json_with_headers(
            "POST",
            &format!("{base}/api/auth/logout"),
            None,
            &[("Cookie", &cookie_pair)],
        );
        assert_eq!(s, 200);
        assert_eq!(logout_res["ok"], true);
        assert_eq!(logout_res["authenticated"], false);
        let clear_hdr = clear_cookie.expect("expected clearing Set-Cookie");
        assert!(clear_hdr.starts_with("teamd_session=;"));
        assert!(clear_hdr.contains("Max-Age=0"));

        // 7. Cloudflare Access RS256-verified JWT via Cf-Access-Jwt-Assertion header -> 200
        let (s, _, _) = http_json_with_headers(
            "GET",
            &format!("{base}/api/projects"),
            None,
            &[("Cf-Access-Jwt-Assertion", JWT_VALID_K1_STR_AUD)],
        );
        assert_eq!(s, 200);

        let (s, _, me_cf) = http_json_with_headers(
            "GET",
            &format!("{base}/api/auth/me"),
            None,
            &[("Cf-Access-Jwt-Assertion", JWT_VALID_K1_STR_AUD)],
        );
        assert_eq!(s, 200);
        assert_eq!(me_cf["authenticated"], true);
        assert_eq!(me_cf["user"], "Owner@Example.COM");
        assert_eq!(me_cf["provider"], "cloudflare");

        // Cloudflare RS256 JWT via CF_Authorization cookie -> 200
        let cf_cookie = format!("CF_Authorization={JWT_VALID_K1_STR_AUD}");
        let (s, _, _) = http_json_with_headers(
            "GET",
            &format!("{base}/api/projects"),
            None,
            &[("Cookie", &cf_cookie)],
        );
        assert_eq!(s, 200);

        // Forged / unsigned JWT -> 401 (RS256 signature verification enforced!)
        let now = crate::auth::now_unix_sec();
        let forged_jwt = make_cf_jwt(&json!({
            "email": "owner@example.com",
            "aud": ["aud-tag-1234567890"],
            "iss": "https://example-team.cloudflareaccess.com",
            "exp": now + 600
        }));
        let (s, _, _) = http_json_with_headers(
            "GET",
            &format!("{base}/api/projects"),
            None,
            &[("Cf-Access-Jwt-Assertion", &forged_jwt)],
        );
        assert_eq!(s, 401);

        // Disallowed email in valid RS256 CF JWT -> 401
        let (s, _, _) = http_json_with_headers(
            "GET",
            &format!("{base}/api/projects"),
            None,
            &[("Cf-Access-Jwt-Assertion", JWT_WRONG_EMAIL)],
        );
        assert_eq!(s, 401);
        let _ = crate::auth::unregister_cf_jwks_verifier(test_domain);

        // 8. Device /heartbeat exempt from human login gate (uses device Bearer token)
        // First create a task & device using authenticated admin session
        let (s, _, created_task) = http_json_with_headers(
            "POST",
            &format!("{base}/api/tasks"),
            Some(json!({
                "project_id": "peers-bridge",
                "area_id": "api",
                "title": "Auth exempt device heartbeat test",
                "priority": "P1"
            })),
            &[("Cookie", &cookie_pair)],
        );
        assert_eq!(s, 201);
        let task_id = created_task["task_id"].as_str().unwrap().to_string();

        let (s, _, dev) = http_json_with_headers(
            "POST",
            &format!("{base}/api/devices"),
            Some(json!({
                "host_id": "auth-test-worker",
                "display_name": "Auth Test Worker",
                "tailscale_ip": "100.64.9.55"
            })),
            &[("Cookie", &cookie_pair)],
        );
        assert_eq!(s, 201);
        let dev_token = dev["token"].as_str().unwrap().to_string();

        // Without Bearer -> 401 (device auth error, not human login gate)
        let (s, _, hb_no_tok) = http_json_with_headers(
            "POST",
            &format!("{base}/heartbeat"),
            Some(json!({"task_id": task_id})),
            &[],
        );
        assert_eq!(s, 401);
        assert_eq!(hb_no_tok["error"], "Invalid or revoked device token.");

        // With Bearer (and NO human cookie/CF header) -> 200
        let auth_hdr = format!("Bearer {dev_token}");
        let (s, _, hb_ok) = http_json_with_headers(
            "POST",
            &format!("{base}/heartbeat"),
            Some(json!({"task_id": task_id, "phase": "coding"})),
            &[("Authorization", &auth_hdr)],
        );
        assert_eq!(s, 200, "device heartbeat failed: {hb_ok:?}");

        // 9. Rate limiting: 5 failed logins -> 6th returns 429
        for _ in 0..5 {
            let (s, _, _) = http_json_with_headers(
                "POST",
                &format!("{base}/api/auth/login"),
                Some(json!({"username": "admin", "password": "bad"})),
                &[("X-Forwarded-For", "203.0.113.77")],
            );
            assert_eq!(s, 401);
        }
        let (s, _, limited) = http_json_with_headers(
            "POST",
            &format!("{base}/api/auth/login"),
            Some(json!({"username": "admin", "password": "correct-horse-battery"})),
            &[("X-Forwarded-For", "203.0.113.77")],
        );
        assert_eq!(s, 429, "expected 429 rate limit, got {limited:?}");

        handle.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn auth_mode_none_me_endpoint_returns_local_authenticated() {
        let (handle, dir) = start_test_server(false);
        let base = format!("http://{}", handle.addr());

        let (s, _, me) = http_json_with_headers("GET", &format!("{base}/api/auth/me"), None, &[]);
        assert_eq!(s, 200);
        assert_eq!(me["authenticated"], true);
        assert_eq!(me["auth_mode"], "none");
        assert_eq!(me["password_enabled"], false);
        assert_eq!(me["cloudflare_enabled"], false);
        assert_eq!(me["user"], "local");
        assert_eq!(me["provider"], "none");

        handle.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mcp_streamable_http_and_token_endpoint_and_auth_guards() {
        let (handle, dir) = start_test_server(true);
        let base = format!("http://{}", handle.addr());

        // 1. POST /api/devices/mcp-token issues device Bearer token & safe snippets
        let (s, _, bad_url) = http_json_with_headers(
            "POST",
            &format!("{base}/api/devices/mcp-token"),
            Some(json!({"display_name": "evil", "teamd_url": "http://x.com/'$(id)'"})),
            &[],
        );
        assert_eq!(s, 400, "disallowed URL chars must fail: {bad_url:?}");

        let (s, _, issued) = http_json_with_headers(
            "POST",
            &format!("{base}/api/devices/mcp-token"),
            Some(json!({"display_name": "Win Claude", "teamd_url": base})),
            &[],
        );
        assert_eq!(s, 201, "mcp-token issue failed: {issued:?}");
        let host_id = issued["host_id"].as_str().unwrap().to_string();
        let token = issued["token"].as_str().unwrap().to_string();
        assert!(host_id.starts_with("mcp-win-claude-"));
        assert_eq!(issued["mcp_url"], format!("{base}/mcp"));
        assert!(issued["snippets"]["claude_code"]
            .as_str()
            .unwrap()
            .contains(&token));
        assert_eq!(issued["tools"].as_array().unwrap().len(), crate::mcp::MCP_TOOL_NAMES.len());

        let auth_hdr = format!("Bearer {token}");

        // 2. GET /mcp -> 405; DELETE /mcp -> 204
        let (s_get, _, _) = http_json_with_headers("GET", &format!("{base}/mcp"), None, &[]);
        assert_eq!(s_get, 405);
        let (s_del, _, _) = http_json_with_headers(
            "DELETE",
            &format!("{base}/mcp"),
            None,
            &[("Authorization", &auth_hdr)],
        );
        assert_eq!(s_del, 204);

        // 3. Invalid Bearer token on /mcp -> 401 even in AuthMode::None
        let (s_bad, _, bad_tok) = http_json_with_headers(
            "POST",
            &format!("{base}/mcp"),
            Some(json!({"jsonrpc": "2.0", "id": 1, "method": "ping"})),
            &[("Authorization", "Bearer pt_bogus_invalid")],
        );
        assert_eq!(s_bad, 401, "invalid bearer must fail: {bad_tok:?}");

        // 4. initialize + notifications/initialized + tools/list
        let init_http = ureq::post(&format!("{base}/mcp"))
            .set("Content-Type", "application/json")
            .set("Authorization", &auth_hdr)
            .send_json(json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": {"protocolVersion": "2025-03-26", "capabilities": {}, "clientInfo": {"name": "test", "version": "1"}}
            }))
            .expect("POST /mcp initialize");
        assert_eq!(init_http.status(), 200);
        let sid = init_http
            .header("Mcp-Session-Id")
            .map(str::to_string)
            .expect("Mcp-Session-Id header missing");
        let init_resp: Value = init_http.into_json().unwrap();
        assert_eq!(init_resp["result"]["serverInfo"]["name"], "peers-team");
        assert_eq!(init_resp["result"]["protocolVersion"], "2025-03-26");

        let (s_notif, _, _) = http_json_with_headers(
            "POST",
            &format!("{base}/mcp"),
            Some(json!({"jsonrpc": "2.0", "method": "notifications/initialized"})),
            &[("Authorization", &auth_hdr), ("Mcp-Session-Id", &sid)],
        );
        assert_eq!(s_notif, 202);

        let (s, _, list_resp) = http_json_with_headers(
            "POST",
            &format!("{base}/mcp"),
            Some(json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"})),
            &[("Authorization", &auth_hdr), ("Mcp-Session-Id", &sid)],
        );
        assert_eq!(s, 200);
        assert_eq!(list_resp["result"]["tools"].as_array().unwrap().len(), crate::mcp::MCP_TOOL_NAMES.len());

        // Verify implicit live heartbeat updated device last_seen_at!
        let (s, _, devs) = http_json_with_headers("GET", &format!("{base}/api/devices"), None, &[]);
        assert_eq!(s, 200);
        let mcp_dev = devs["devices"]
            .as_array()
            .unwrap()
            .iter()
            .find(|d| d["host_id"] == host_id)
            .expect("mcp device must appear in /api/devices");
        assert!(
            mcp_dev["last_seen_at"].as_i64().unwrap_or(0) > 0,
            "MCP call must auto-update device last_seen_at"
        );

        // 5. Call tools: team_overview, list_tasks, next_task, claim_task, heartbeat, open_decision, check_decisions, submit_evidence
        let call_mcp = |id: i64, name: &str, arguments: Value| {
            http_json_with_headers(
                "POST",
                &format!("{base}/mcp"),
                Some(json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "method": "tools/call",
                    "params": { "name": name, "arguments": arguments }
                })),
                &[("Authorization", &auth_hdr), ("Mcp-Session-Id", &sid)],
            )
        };

        let (s, _, ov) = call_mcp(3, "team_overview", json!({}));
        assert_eq!(s, 200);
        assert_eq!(ov["result"]["isError"], false);
        assert!(ov["result"]["structuredContent"]["kpi"].is_object());

        let (s, _, next_r) = call_mcp(4, "next_task", json!({}));
        assert_eq!(s, 200);
        assert_eq!(next_r["result"]["isError"], false);
        let tasks_arr = next_r["result"]["structuredContent"]["actionable_tasks"]
            .as_array()
            .unwrap();
        assert!(!tasks_arr.is_empty());
        let target_tid = tasks_arr[0]["task_id"].as_str().unwrap().to_string();

        let (s, _, claim_r) = call_mcp(
            5,
            "claim_task",
            json!({"task_id": target_tid, "status": "running"}),
        );
        assert_eq!(s, 200);
        assert_eq!(claim_r["result"]["isError"], false);
        assert_eq!(claim_r["result"]["structuredContent"]["status"], "running");

        let (s, _, hb_r) = call_mcp(
            6,
            "heartbeat",
            json!({"task_id": target_tid, "fork_id": "fk_mcp_test", "phase": "coding"}),
        );
        assert_eq!(s, 200);
        assert_eq!(hb_r["result"]["isError"], false);

        let (s, _, dec_r) = call_mcp(
            7,
            "open_decision",
            json!({"title": "MCP 테스트 결단", "body": "진행할까요?", "kind": "decision", "needs_human": true}),
        );
        assert_eq!(s, 200);
        assert_eq!(dec_r["result"]["isError"], false);
        assert_eq!(dec_r["result"]["structuredContent"]["status"], "needs_human");

        let (s, _, chk_r) = call_mcp(8, "check_decisions", json!({"status": "needs_human"}));
        assert_eq!(s, 200);
        assert_eq!(chk_r["result"]["isError"], false);
        assert!(!chk_r["result"]["structuredContent"]["threads"]
            .as_array()
            .unwrap()
            .is_empty());

        let (s, _, ev_r) = call_mcp(
            9,
            "submit_evidence",
            json!({
                "task_id": target_tid,
                "fork_id": "fk_mcp_test",
                "target_head": "abcdef1234567890",
                "decision": "pass",
                "producer_model": "agy/gemini-4-neon-high",
                "coder_model": "devin/swe-2-1-max",
                "reason": "MCP evidence ok",
                "checked_commands": ["cargo test"],
                "merge_danger": {"door": "two-way", "blast_radius": "isolated test"},
                "idempotency_key": "mcp-ev-1"
            }),
        );
        assert_eq!(s, 200);
        assert_eq!(ev_r["result"]["isError"], false, "submit_evidence error: {ev_r:?}");

        // 6. Unknown method (-32601) and unknown tool (-32602)
        let (s, _, m_err) = http_json_with_headers(
            "POST",
            &format!("{base}/mcp"),
            Some(json!({"jsonrpc": "2.0", "id": 10, "method": "no/such/method"})),
            &[("Authorization", &auth_hdr)],
        );
        assert_eq!(s, 200);
        assert_eq!(m_err["error"]["code"], -32601);

        let (s, _, t_err) = call_mcp(11, "does_not_exist", json!({}));
        assert_eq!(s, 200);
        assert_eq!(t_err["error"]["code"], -32602);

        // 7. Malformed JSON -> 400 with -32700
        let raw_bad = ureq::post(&format!("{base}/mcp"))
            .set("Content-Type", "application/json")
            .set("Authorization", &auth_hdr)
            .send_string("{not-json");
        match raw_bad {
            Err(ureq::Error::Status(code, resp)) => {
                assert_eq!(code, 400);
                let v: Value = serde_json::from_str(&resp.into_string().unwrap()).unwrap();
                assert_eq!(v["error"]["code"], -32700);
            }
            other => panic!("expected 400 parse error, got {other:?}"),
        }

        handle.shutdown();
        let _ = std::fs::remove_dir_all(&dir);

        // 8. When password auth is enabled, unauthenticated POST /mcp MUST return 401,
        //    while valid device Bearer token succeeds!
        let pw_hash = crate::auth::hash_password_with_iterations("pw-secret", 1_000);
        let auth = AuthConfig {
            mode: AuthMode::Password,
            admin_user: "admin".to_string(),
            admin_password_hash: Some(pw_hash),
            session_secret: "secret-mcp-auth-test-0123456789abcdef".to_string(),
            session_ttl_sec: 3600,
            cf_allowed_emails: Vec::new(),
            cf_aud: None,
            cf_team_domain: None,
        };
        let (ah, auth_dir) = start_test_server_with_auth(true, auth);
        let abase = format!("http://{}", ah.addr());

        let (s_unauth, _, _) = http_json_with_headers(
            "POST",
            &format!("{abase}/mcp"),
            Some(json!({"jsonrpc": "2.0", "id": 1, "method": "ping"})),
            &[],
        );
        assert_eq!(s_unauth, 401);

        let (s_login, set_cookie, _) = http_json_with_headers(
            "POST",
            &format!("{abase}/api/auth/login"),
            Some(json!({"username": "admin", "password": "pw-secret"})),
            &[],
        );
        assert_eq!(s_login, 200);
        let cookie = set_cookie
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_string();

        let (s_iss, _, iss) = http_json_with_headers(
            "POST",
            &format!("{abase}/api/devices/mcp-token"),
            Some(json!({"display_name": "AuthAgent", "teamd_url": abase})),
            &[("Cookie", &cookie)],
        );
        assert_eq!(s_iss, 201, "auth mcp-token issue failed: {iss:?}");
        let dev_auth = format!("Bearer {}", iss["token"].as_str().unwrap());

        let (s_ok, _, ok_ping) = http_json_with_headers(
            "POST",
            &format!("{abase}/mcp"),
            Some(json!({"jsonrpc": "2.0", "id": 1, "method": "ping"})),
            &[("Authorization", &dev_auth)],
        );
        assert_eq!(s_ok, 200, "device bearer /mcp failed: {ok_ping:?}");

        ah.shutdown();
        let _ = std::fs::remove_dir_all(&auth_dir);
    }

    #[test]
    fn three_party_blind_e2ee_relay_tunnel_delivers_heartbeat_evidence_and_mcp() {
        use peers_relay::tunnel::{
            relay_http_request_blocking, BackgroundRelayHandle, RelayClientConfig,
            TunnelHttpRequest,
        };
        use peers_relay::RelayConfig;

        // 1. Start real peers-relay on a background thread
        let relay = BackgroundRelayHandle::start(RelayConfig {
            host: "127.0.0.1".to_string(),
            port: 0,
            ..Default::default()
        })
        .expect("start background relay");
        let relay_url = format!("ws://{}", relay.addr());

        // 2. Start real TeamServer with password auth ENABLED + --relay-url
        let dir = std::env::temp_dir().join(format!("peers-team-relay-e2ee-{}", db::new_id("")));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let pw_hash = crate::auth::hash_password_with_iterations("relay-pass", 1_000);
        let cfg = ServerConfig {
            host: "127.0.0.1".to_string(),
            port: 0,
            db_path: dir.join("teamd.db"),
            seed: true,
            evidence_dir: dir.join("evidence"),
            watchdog_sec: 0,
            relay_url: Some(relay_url.clone()),
            relay_key_file: Some(dir.join("relay-host-key.json")),
            auth: AuthConfig {
                mode: AuthMode::Password,
                admin_user: "admin".to_string(),
                admin_password_hash: Some(pw_hash),
                session_secret: "relay-e2ee-test-session-secret-0123456".to_string(),
                session_ttl_sec: 3600,
                cf_allowed_emails: Vec::new(),
                cf_aud: None,
                cf_team_domain: None,
            },
            ..ServerConfig::default()
        };
        let srv = TeamServer::bind(cfg).expect("bind teamd with relay");
        let handle = srv.serve_in_background();
        let base = format!("http://{}", handle.addr());

        // Wait until /health reports relay.connected == true
        let mut host_id = String::new();
        let mut sign_pub = String::new();
        let mut connected = false;
        for _ in 0..60 {
            let (s, _, h) = http_json_with_headers("GET", &format!("{base}/health"), None, &[]);
            assert_eq!(s, 200);
            if h["relay"]["connected"] == true {
                host_id = h["relay"]["host_id"].as_str().unwrap().to_string();
                sign_pub = h["relay"]["sign_pub"].as_str().unwrap().to_string();
                connected = true;
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
        assert!(connected, "teamd relay uplink failed to connect");

        // Login as human to create a device Bearer token + get a seeded task ID
        let (s, set_cookie, _) = http_json_with_headers(
            "POST",
            &format!("{base}/api/auth/login"),
            Some(json!({"username": "admin", "password": "relay-pass"})),
            &[],
        );
        assert_eq!(s, 200);
        let cookie = set_cookie.unwrap().split(';').next().unwrap().to_string();

        let (s, _, dev) = http_json_with_headers(
            "POST",
            &format!("{base}/api/devices"),
            Some(json!({"host_id": "relay-remote-1", "display_name": "Relay Remote"})),
            &[("Cookie", &cookie)],
        );
        assert_eq!(s, 201);
        let dev_token = dev["token"].as_str().unwrap().to_string();

        let (s, _, tasks) = http_json_with_headers(
            "GET",
            &format!("{base}/api/tasks"),
            None,
            &[("Cookie", &cookie)],
        );
        assert_eq!(s, 200);
        let task_id = tasks["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["status"] == "running" || t["status"] == "queued")
            .unwrap()["task_id"]
            .as_str()
            .unwrap()
            .to_string();

        // 3. Deliver POST /heartbeat, POST /evidence, and POST /mcp THROUGH blind E2EE relay!
        let rcfg = RelayClientConfig::new(&relay_url, &host_id, &sign_pub).unwrap();
        let auth_hdr = format!("Bearer {dev_token}");

        let hb_resp = relay_http_request_blocking(
            &rcfg,
            &TunnelHttpRequest {
                method: "POST".to_string(),
                path: "/heartbeat".to_string(),
                headers: vec![
                    ("Content-Type".to_string(), "application/json".to_string()),
                    ("Authorization".to_string(), auth_hdr.clone()),
                ],
                body: json!({"task_id": task_id, "fork_id": "fk_relay_1", "phase": "coding"}).to_string(),
            },
            Duration::from_secs(5),
        )
        .expect("relay heartbeat");
        assert_eq!(hb_resp.status, 200, "relay heartbeat failed: {}", hb_resp.body);

        let ev_resp = relay_http_request_blocking(
            &rcfg,
            &TunnelHttpRequest {
                method: "POST".to_string(),
                path: "/evidence".to_string(),
                headers: vec![
                    ("Content-Type".to_string(), "application/json".to_string()),
                    ("Authorization".to_string(), auth_hdr.clone()),
                ],
                body: json!({
                    "schema_version": 2,
                    "task_id": task_id,
                    "fork_id": "fk_relay_1",
                    "target_head": "deadbeef12345678",
                    "decision": "pass",
                    "producer_model": "agy/gemini-4-neon-high",
                    "coder_model": "devin/swe-2-1-max",
                    "reason": "e2ee relay verified",
                    "checked_commands": ["cargo test"],
                    "merge_danger": {"door": "two-way", "blast_radius": "relay e2e"},
                    "idempotency_key": "relay-e2e-ev-1"
                })
                .to_string(),
            },
            Duration::from_secs(5),
        )
        .expect("relay evidence");
        assert_eq!(ev_resp.status, 200, "relay evidence failed: {}", ev_resp.body);

        let mcp_resp = relay_http_request_blocking(
            &rcfg,
            &TunnelHttpRequest {
                method: "POST".to_string(),
                path: "/mcp".to_string(),
                headers: vec![
                    ("Content-Type".to_string(), "application/json".to_string()),
                    ("Authorization".to_string(), auth_hdr),
                ],
                body: json!({"jsonrpc": "2.0", "id": 1, "method": "ping"}).to_string(),
            },
            Duration::from_secs(5),
        )
        .expect("relay mcp ping");
        assert_eq!(mcp_resp.status, 200, "relay mcp failed: {}", mcp_resp.body);

        // 4. Disallowed non-agent admin path through tunnel is rejected with 502!
        let admin_resp = relay_http_request_blocking(
            &rcfg,
            &TunnelHttpRequest {
                method: "GET".to_string(),
                path: "/api/projects".to_string(),
                headers: vec![],
                body: String::new(),
            },
            Duration::from_secs(5),
        )
        .expect("tunnel should return 502 on disallowed path");
        assert_eq!(admin_resp.status, 502);

        // 5. Unauthenticated /mcp (missing device Bearer/X-Device-Token) is rejected at tunnel boundary (502)!
        let unauth_mcp = relay_http_request_blocking(
            &rcfg,
            &TunnelHttpRequest {
                method: "POST".to_string(),
                path: "/mcp".to_string(),
                headers: vec![("Content-Type".to_string(), "application/json".to_string())],
                body: json!({"jsonrpc": "2.0", "id": 2, "method": "ping"}).to_string(),
            },
            Duration::from_secs(5),
        )
        .expect("tunnel should return 502 on unauthenticated /mcp");
        assert_eq!(unauth_mcp.status, 502);

        handle.shutdown();
        relay.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    // ------------------------------------------------------------------
    // QR pairing, DPoP credentials, self-lockout guard (BB-02/BB-03 E2E)
    // ------------------------------------------------------------------

    use crate::auth::test_support::TestKey;

    fn enroll_test_device(base: &str, host_id: &str) -> String {
        let (s, code_res) = http_json(
            "POST",
            &format!("{base}/api/devices/enroll-token"),
            Some(json!({"os": "macos", "display_name": host_id})),
            None,
        );
        assert_eq!(s, 201, "enroll-token failed: {code_res:?}");
        let code = code_res["code"].as_str().unwrap().to_string();
        let (s, dev) = http_json(
            "POST",
            &format!("{base}/api/devices/enroll"),
            Some(json!({"code": code, "host_id": host_id})),
            None,
        );
        assert_eq!(s, 201, "enroll failed: {dev:?}");
        dev["token"].as_str().unwrap().to_string()
    }

    fn read_local_token(dir: &std::path::Path) -> String {
        std::fs::read_to_string(dir.join("local-access-token"))
            .expect("server must provision local-access-token")
            .trim()
            .to_string()
    }

    fn issue_pairing_code(base: &str, headers: &[(&str, &str)]) -> (String, Value) {
        let (s, set_cookie, res) =
            http_json_with_headers("POST", &format!("{base}/api/access/pair"), Some(json!({})), headers);
        assert_eq!(s, 201, "pair failed: {res:?} (cookie {set_cookie:?})");
        (res["code"].as_str().unwrap().to_string(), res)
    }

    #[test]
    fn access_pairing_exchange_single_use_and_rate_limit_e2e() {
        let (handle, dir) = start_test_server(false);
        let base = format!("http://{}", handle.addr());

        // 1. Anonymous session probe (open mode): authenticated=false, shape pinned.
        let (s, _, session) = http_json_with_headers("GET", &format!("{base}/api/access/session"), None, &[]);
        assert_eq!(s, 200);
        assert_eq!(session["authenticated"], false);
        assert_eq!(session["via"], Value::Null);
        assert_eq!(session["credential_id"], Value::Null);
        assert_eq!(session["require_sign_in"], false);
        assert_eq!(session["auth_mode"], "none");
        assert_eq!(session["password_enabled"], false);
        assert_eq!(session["cloudflare_enabled"], false);
        assert_eq!(session["device_bound"], false);

        // 2. Anonymous pair in open mode (bootstrap): 10-minute XXXX-XXXX code.
        let (code, pair_res) = issue_pairing_code(&base, &[]);
        assert_eq!(code.len(), 9);
        assert_eq!(&code[4..5], "-");
        let expires_at = pair_res["expires_at"].as_i64().unwrap();
        let ttl = pair_res["ttl_sec"].as_i64().unwrap();
        assert_eq!(ttl, 600);
        let now = db::now_ms();
        assert!(expires_at > now && expires_at <= now + 600_000);
        assert_eq!(pair_res["pair_fragment"], format!("#pair={code}"));

        // 3. Exchange (browser mode) -> HttpOnly cookie + credential.
        let (s, set_cookie, ex) = http_json_with_headers(
            "POST",
            &format!("{base}/api/access/exchange"),
            Some(json!({"code": code, "label": "test-browser", "mode": "browser"})),
            &[],
        );
        assert_eq!(s, 200, "exchange failed: {ex:?}");
        assert_eq!(ex["authenticated"], true);
        assert_eq!(ex["kind"], "browser_session");
        assert_eq!(ex["label"], "test-browser");
        let cred_id = ex["credential_id"].as_str().unwrap().to_string();
        assert!(cred_id.starts_with("cred-"));
        let cookie = set_cookie.expect("exchange must set teamd_session cookie");
        assert!(cookie.starts_with("teamd_session=cred."));
        assert!(cookie.contains("HttpOnly"));
        assert!(cookie.contains("SameSite=Lax"));
        assert!(cookie.contains("Path=/"));
        assert!(!cookie.contains("Secure"), "plain HTTP must not set Secure");
        let cookie_hdr = cookie.split(';').next().unwrap().to_string();

        // 4. Single-use: a second exchange of the SAME code fails 401.
        let (s, _, replay) = http_json_with_headers(
            "POST",
            &format!("{base}/api/access/exchange"),
            Some(json!({"code": code})),
            &[],
        );
        assert_eq!(s, 401, "single-use violation: {replay:?}");
        assert_eq!(replay["code"], "invalid_or_expired_code");

        // 5. The paired cookie authenticates /api/access/session and /api/auth/me.
        let (s, _, me) = http_json_with_headers(
            "GET",
            &format!("{base}/api/access/session"),
            None,
            &[("Cookie", &cookie_hdr)],
        );
        assert_eq!(s, 200);
        assert_eq!(me["authenticated"], true);
        assert_eq!(me["via"], "browser_session");
        assert_eq!(me["credential_id"], cred_id.as_str());
        assert_eq!(me["device_bound"], false);

        let (s, _, auth_me) = http_json_with_headers(
            "GET",
            &format!("{base}/api/auth/me"),
            None,
            &[("Cookie", &cookie_hdr)],
        );
        assert_eq!(s, 200);
        assert_eq!(auth_me["authenticated"], true);
        assert_eq!(auth_me["credential_id"], cred_id.as_str());
        assert_eq!(auth_me["require_sign_in"], false);
        assert_eq!(auth_me["auth_mode"], "none");

        // 6. Credentials list marks the caller's credential as current.
        let (s, _, creds) = http_json_with_headers(
            "GET",
            &format!("{base}/api/access/credentials"),
            None,
            &[("Cookie", &cookie_hdr)],
        );
        assert_eq!(s, 200);
        assert_eq!(creds["require_sign_in"], false);
        let list = creds["credentials"].as_array().unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0]["cred_id"], cred_id.as_str());
        assert_eq!(list[0]["current"], true);
        assert_eq!(list[0]["device_bound"], false);
        assert_eq!(list[0]["kind"], "browser_session");
        assert!(list[0].get("secret_hash").is_none(), "secrets must never be listed");

        // 7. Expired code: force expiry directly in SQLite, then try to exchange.
        let (expired_code, _) = issue_pairing_code(&base, &[]);
        {
            let conn = Connection::open(dir.join("teamd.db")).unwrap();
            let changed = conn
                .execute(
                    "UPDATE pairing_codes SET expires_at = ?1 WHERE code_hash = ?2",
                    rusqlite::params![db::now_ms() - 1, crate::auth::hash_pairing_code(&expired_code)],
                )
                .unwrap();
            assert_eq!(changed, 1);
        }
        let (s, _, exp_res) = http_json_with_headers(
            "POST",
            &format!("{base}/api/access/exchange"),
            Some(json!({"code": expired_code})),
            &[],
        );
        assert_eq!(s, 401, "expired code must be rejected: {exp_res:?}");
        assert_eq!(exp_res["code"], "invalid_or_expired_code");

        // 8. Brute force: 5 failed exchanges from one client key -> 429.
        for _ in 0..5 {
            let (s, _, body) = http_json_with_headers(
                "POST",
                &format!("{base}/api/access/exchange"),
                Some(json!({"code": "AAAA-AAAA"})),
                &[("X-Forwarded-For", "198.51.100.77")],
            );
            assert_eq!(s, 401, "bad code should 401: {body:?}");
        }
        let (s, _, limited) = http_json_with_headers(
            "POST",
            &format!("{base}/api/access/exchange"),
            Some(json!({"code": "BBBB-BBBB"})),
            &[("X-Forwarded-For", "198.51.100.77")],
        );
        assert_eq!(s, 429, "6th attempt must be rate limited: {limited:?}");
        assert!(limited["error"].as_str().unwrap().contains("Too many"));

        handle.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn require_sign_in_self_lockout_guard_and_gating_e2e() {
        let (handle, dir) = start_test_server(false);
        let base = format!("http://{}", handle.addr());

        // 1. Anonymous enabling require_sign_in -> 409 self-lockout guard.
        let (s, _, guard) = http_json_with_headers(
            "PUT",
            &format!("{base}/api/access/require-sign-in"),
            Some(json!({"enabled": true})),
            &[],
        );
        assert_eq!(s, 409, "anonymous must hit self-lockout guard: {guard:?}");
        assert_eq!(guard["code"], "sign_in_this_device_first");
        assert!(guard["error"].as_str().unwrap().contains("Sign in"));

        // 2. Machine device token -> 403 machine_access_management_forbidden.
        let device_token = enroll_test_device(&base, "lockout-host");
        let (s, _, machine) = http_json_with_headers(
            "PUT",
            &format!("{base}/api/access/require-sign-in"),
            Some(json!({"enabled": true})),
            &[("Authorization", &format!("Bearer {device_token}"))],
        );
        assert_eq!(s, 403, "machine must be forbidden: {machine:?}");
        assert_eq!(machine["code"], "machine_access_management_forbidden");

        // Machine tokens are equally forbidden from pair + credentials listing.
        let (s, _, pair_machine) = http_json_with_headers(
            "POST",
            &format!("{base}/api/access/pair"),
            Some(json!({})),
            &[("Authorization", &format!("Bearer {device_token}"))],
        );
        assert_eq!(s, 403);
        assert_eq!(pair_machine["code"], "machine_access_management_forbidden");
        let (s, _, creds_machine) = http_json_with_headers(
            "GET",
            &format!("{base}/api/access/credentials"),
            None,
            &[("Authorization", &format!("Bearer {device_token}"))],
        );
        assert_eq!(s, 403);
        assert_eq!(creds_machine["code"], "machine_access_management_forbidden");

        // 3. Paired browser credential may enable require_sign_in (200).
        let (code, _) = issue_pairing_code(&base, &[]);
        let (s, set_cookie, ex) = http_json_with_headers(
            "POST",
            &format!("{base}/api/access/exchange"),
            Some(json!({"code": code, "label": "owner-browser", "mode": "browser"})),
            &[],
        );
        assert_eq!(s, 200, "{ex:?}");
        let cookie_hdr = set_cookie.unwrap().split(';').next().unwrap().to_string();
        let (s, _, enabled) = http_json_with_headers(
            "PUT",
            &format!("{base}/api/access/require-sign-in"),
            Some(json!({"enabled": true})),
            &[("Cookie", &cookie_hdr)],
        );
        assert_eq!(s, 200, "owner browser must enable: {enabled:?}");
        assert_eq!(enabled["require_sign_in"], true);

        // 4. require_sign_in now gates every non-exempt route.
        let (s, unauth) = http_json("GET", &format!("{base}/api/projects"), None, None);
        assert_eq!(s, 401, "anonymous must be gated: {unauth:?}");
        let (s, _, ok) = http_json_with_headers(
            "GET",
            &format!("{base}/api/projects"),
            None,
            &[("Cookie", &cookie_hdr)],
        );
        assert_eq!(s, 200, "paired cookie must pass the gate");
        assert!(ok["projects"].as_array().is_some());

        // 5. /api/auth/me reflects the new policy for anonymous callers.
        let (s, _, me) = http_json_with_headers("GET", &format!("{base}/api/auth/me"), None, &[]);
        assert_eq!(s, 200);
        assert_eq!(me["authenticated"], false);
        assert_eq!(me["require_sign_in"], true);

        // 6. Loopback local token authenticates (auto-provisioned, 0600).
        let local_token = read_local_token(&dir);
        let (s, _, lat_session) = http_json_with_headers(
            "GET",
            &format!("{base}/api/access/session"),
            None,
            &[("Authorization", &format!("Bearer {local_token}"))],
        );
        assert_eq!(s, 200);
        assert_eq!(lat_session["authenticated"], true);
        assert_eq!(lat_session["via"], "local_token");
        assert_eq!(lat_session["device_bound"], false);
        let (s, _) = http_json(
            "GET",
            &format!("{base}/api/projects"),
            None,
            Some(&local_token),
        );
        assert_eq!(s, 200, "local token must pass the require_sign_in gate");

        // 7. A wrong local token is rejected.
        let (s, bad) = http_json(
            "GET",
            &format!("{base}/api/projects"),
            None,
            Some("definitely-not-the-local-token"),
        );
        assert_eq!(s, 401, "forged local token must fail: {bad:?}");

        // 8. Anonymous may disable again (open mode fallback is a no-op -> but
        //    require_sign_in is on, so the kernel rejects anonymous 401).
        let (s, _, anon_off) = http_json_with_headers(
            "PUT",
            &format!("{base}/api/access/require-sign-in"),
            Some(json!({"enabled": false})),
            &[],
        );
        assert_eq!(s, 401, "anonymous cannot disable while gated: {anon_off:?}");

        // 9. Owner (local token) disables -> 200 and the gate reopens.
        let (s, _, off) = http_json_with_headers(
            "PUT",
            &format!("{base}/api/access/require-sign-in"),
            Some(json!({"enabled": false})),
            &[("Authorization", &format!("Bearer {local_token}"))],
        );
        assert_eq!(s, 200, "local token must disable: {off:?}");
        assert_eq!(off["require_sign_in"], false);
        let (s, _) = http_json("GET", &format!("{base}/api/projects"), None, None);
        assert_eq!(s, 200, "gate must reopen after disable");

        handle.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dpop_credential_pairing_proof_and_revocation_e2e() {
        let (handle, dir) = start_test_server(false);
        let base = format!("http://{}", handle.addr());
        let now = crate::auth::now_unix_sec();

        // Bootstrap a browser owner, then enable require_sign_in for hard gating.
        let (code, _) = issue_pairing_code(&base, &[]);
        let (s, set_cookie, ex) = http_json_with_headers(
            "POST",
            &format!("{base}/api/access/exchange"),
            Some(json!({"code": code, "label": "owner", "mode": "browser"})),
            &[],
        );
        assert_eq!(s, 200, "{ex:?}");
        let cookie_hdr = set_cookie.unwrap().split(';').next().unwrap().to_string();
        let local_token = read_local_token(&dir);
        let (s, _, _) = http_json_with_headers(
            "PUT",
            &format!("{base}/api/access/require-sign-in"),
            Some(json!({"enabled": true})),
            &[("Authorization", &format!("Bearer {local_token}"))],
        );
        assert_eq!(s, 200);

        // Pair a CLI device and exchange in DPoP mode with a valid ES256 proof.
        let key = TestKey::p256();
        let (cli_code, _) = issue_pairing_code(&base, &[("Cookie", &cookie_hdr)]);
        let exchange_htu = format!("{base}/api/access/exchange");
        let proof = key.proof("POST", &exchange_htu, None, now);
        let (s, _, dpop_ex) = http_json_with_headers(
            "POST",
            &exchange_htu,
            Some(json!({"code": cli_code, "label": "cli-agent", "mode": "dpop"})),
            &[("DPoP", &proof)],
        );
        assert_eq!(s, 200, "DPoP exchange failed: {dpop_ex:?}");
        assert_eq!(dpop_ex["kind"], "cli_dpop");
        assert_eq!(dpop_ex["token_type"], "DPoP");
        assert_eq!(dpop_ex["jkt"], key.jkt());
        let access_token = dpop_ex["access_token"].as_str().unwrap().to_string();
        let dpop_cred = dpop_ex["credential_id"].as_str().unwrap().to_string();
        assert!(access_token.starts_with("cred."));

        // DPoP credential + valid proof (GET, htu, ath) passes the gate.
        let htu = format!("{base}/api/projects");
        let ath = crate::auth::dpop_ath(&access_token);
        let proof = key.proof("GET", &htu, Some(&ath), now);
        let (s, _, ok) = http_json_with_headers(
            "GET",
            &htu,
            None,
            &[
                ("Authorization", &format!("Bearer {access_token}")),
                ("DPoP", &proof),
            ],
        );
        assert_eq!(s, 200, "DPoP token + proof must pass: {ok:?}");

        // Same token WITHOUT a proof -> 401.
        let (s, _, noproof) = http_json_with_headers(
            "GET",
            &htu,
            None,
            &[("Authorization", &format!("Bearer {access_token}"))],
        );
        assert_eq!(s, 401, "DPoP token without proof must fail: {noproof:?}");

        // Proof signed by a DIFFERENT key -> 401 (jkt binding).
        let impostor = TestKey::ed25519();
        let forged = impostor.proof("GET", &htu, Some(&ath), now);
        let (s, _, wrong_key) = http_json_with_headers(
            "GET",
            &htu,
            None,
            &[
                ("Authorization", &format!("Bearer {access_token}")),
                ("DPoP", &forged),
            ],
        );
        assert_eq!(s, 401, "foreign key must fail: {wrong_key:?}");

        // Replayed proof (same jti) -> 401.
        let (s, _, replayed) = http_json_with_headers(
            "GET",
            &htu,
            None,
            &[
                ("Authorization", &format!("Bearer {access_token}")),
                ("DPoP", &proof),
            ],
        );
        assert_eq!(s, 401, "replayed jti must fail: {replayed:?}");

        // Ed25519 (EdDSA) keys are equally supported for a second CLI credential.
        let ed_key = TestKey::ed25519();
        let (code2, _) = issue_pairing_code(&base, &[("Cookie", &cookie_hdr)]);
        let proof2 = ed_key.proof("POST", &exchange_htu, None, now);
        let (s, _, ex2) = http_json_with_headers(
            "POST",
            &exchange_htu,
            Some(json!({"code": code2, "label": "ed-cli", "mode": "dpop"})),
            &[("DPoP", &proof2)],
        );
        assert_eq!(s, 200, "EdDSA exchange failed: {ex2:?}");
        let ed_token = ex2["access_token"].as_str().unwrap().to_string();
        let ed_cred = ex2["credential_id"].as_str().unwrap().to_string();
        let ed_proof = ed_key.proof("GET", &htu, Some(&crate::auth::dpop_ath(&ed_token)), now);
        let (s, _, _) = http_json_with_headers(
            "GET",
            &htu,
            None,
            &[
                ("Authorization", &format!("Bearer {ed_token}")),
                ("DPoP", &ed_proof),
            ],
        );
        assert_eq!(s, 200, "Ed25519 DPoP credential must pass");

        // Credentials listing: both CLI credentials are device_bound.
        let (s, _, creds) = http_json_with_headers(
            "GET",
            &format!("{base}/api/access/credentials"),
            None,
            &[("Cookie", &cookie_hdr)],
        );
        assert_eq!(s, 200);
        let list = creds["credentials"].as_array().unwrap();
        assert_eq!(list.len(), 3);
        let dpop_row = list.iter().find(|c| c["cred_id"] == dpop_cred.as_str()).unwrap();
        assert_eq!(dpop_row["device_bound"], true);
        assert_eq!(dpop_row["current"], false);
        let browser_row = list
            .iter()
            .find(|c| c["kind"] == "browser_session")
            .unwrap();
        assert_eq!(browser_row["current"], true);

        // Revoking the DPoP credential immediately locks it out (monotonic).
        let (s, _, revoked) = http_json_with_headers(
            "DELETE",
            &format!("{base}/api/access/credentials/{dpop_cred}"),
            None,
            &[("Cookie", &cookie_hdr)],
        );
        assert_eq!(s, 200, "revoke failed: {revoked:?}");
        assert_eq!(revoked["revoked"], true);
        assert_eq!(revoked["cred_id"], dpop_cred.as_str());

        let fresh_proof = key.proof("GET", &htu, Some(&ath), now);
        let (s, _, dead) = http_json_with_headers(
            "GET",
            &htu,
            None,
            &[
                ("Authorization", &format!("Bearer {access_token}")),
                ("DPoP", &fresh_proof),
            ],
        );
        assert_eq!(s, 401, "revoked credential must fail instantly: {dead:?}");

        // Revoking again -> 404.
        let (s, _, gone) = http_json_with_headers(
            "DELETE",
            &format!("{base}/api/access/credentials/{dpop_cred}"),
            None,
            &[("Cookie", &cookie_hdr)],
        );
        assert_eq!(s, 404, "double revoke must 404: {gone:?}");

        // Anonymous cannot revoke (kernel: can_manage_access).
        let (s, _, anon_revoke) = http_json_with_headers(
            "DELETE",
            &format!("{base}/api/access/credentials/{ed_cred}"),
            None,
            &[],
        );
        assert_eq!(s, 401, "anonymous revoke must 401: {anon_revoke:?}");

        // Revoking the caller's own browser session clears the cookie and locks it out.
        let browser_cred = browser_row["cred_id"].as_str().unwrap().to_string();
        let (s, clear_cookie, self_revoke) = http_json_with_headers(
            "DELETE",
            &format!("{base}/api/access/credentials/{browser_cred}"),
            None,
            &[("Cookie", &cookie_hdr)],
        );
        assert_eq!(s, 200, "self revoke failed: {self_revoke:?}");
        assert_eq!(self_revoke["revoked"], true);
        let clear = clear_cookie.expect("self revoke must clear the session cookie");
        assert!(clear.contains("teamd_session="));
        assert!(clear.contains("Max-Age=0"));
        let (s, _, locked_out) = http_json_with_headers(
            "GET",
            &format!("{base}/api/projects"),
            None,
            &[("Cookie", &cookie_hdr)],
        );
        assert_eq!(s, 401, "revoked browser cookie must fail instantly: {locked_out:?}");

        // /api/auth/me stays exempt and reports unauthenticated (not crashed).
        let (s, _, me) = http_json_with_headers("GET", &format!("{base}/api/auth/me"), None, &[]);
        assert_eq!(s, 200);
        assert_eq!(me["authenticated"], false);
        assert_eq!(me["require_sign_in"], true);

        handle.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn password_mode_access_routes_and_local_token_e2e() {
        // In password mode the existing login flow stays 100% backward compatible
        // while /api/access/* routes remain usable by session + local token owners.
        let pw_hash = crate::auth::hash_password_with_iterations("correct-horse-battery", 1_000);
        let auth = AuthConfig {
            mode: AuthMode::Password,
            admin_user: "admin".to_string(),
            admin_password_hash: Some(pw_hash),
            session_secret: "test-session-secret-0123456789abcdef".to_string(),
            session_ttl_sec: 3600,
            ..AuthConfig::default()
        };
        let (handle, dir) = start_test_server_with_auth(false, auth);
        let base = format!("http://{}", handle.addr());

        // Anonymous is gated on regular routes but session probe is exempt.
        let (s, gated) = http_json("GET", &format!("{base}/api/projects"), None, None);
        assert_eq!(s, 401, "{gated:?}");
        let (s, _, session) = http_json_with_headers("GET", &format!("{base}/api/access/session"), None, &[]);
        assert_eq!(s, 200);
        assert_eq!(session["authenticated"], false);
        assert_eq!(session["auth_mode"], "password");
        assert_eq!(session["password_enabled"], true);

        // Password login still works and /api/auth/me reports the session.
        let (s, set_cookie, login) = http_json_with_headers(
            "POST",
            &format!("{base}/api/auth/login"),
            Some(json!({"username": "admin", "password": "correct-horse-battery"})),
            &[],
        );
        assert_eq!(s, 200, "login failed: {login:?}");
        let pw_cookie = set_cookie.unwrap().split(';').next().unwrap().to_string();
        let (s, _, me) = http_json_with_headers(
            "GET",
            &format!("{base}/api/auth/me"),
            None,
            &[("Cookie", &pw_cookie)],
        );
        assert_eq!(s, 200);
        assert_eq!(me["authenticated"], true);
        assert_eq!(me["user"], "admin");
        assert_eq!(me["provider"], "password");
        assert_eq!(me["credential_id"], Value::Null);

        // Password session may issue pairing codes (can_manage_access -> owner session).
        let (s, _, pair) = http_json_with_headers(
            "POST",
            &format!("{base}/api/access/pair"),
            Some(json!({})),
            &[("Cookie", &pw_cookie)],
        );
        assert_eq!(s, 201, "password session must manage pairing: {pair:?}");
        let code = pair["code"].as_str().unwrap().to_string();

        // Exchange works even under password mode (exempt + code is the proof).
        let (s, set_cookie, ex) = http_json_with_headers(
            "POST",
            &format!("{base}/api/access/exchange"),
            Some(json!({"code": code, "label": "pw-browser", "mode": "browser"})),
            &[],
        );
        assert_eq!(s, 200, "{ex:?}");
        let cred_cookie = set_cookie.unwrap().split(';').next().unwrap().to_string();
        let (s, _, me2) = http_json_with_headers(
            "GET",
            &format!("{base}/api/auth/me"),
            None,
            &[("Cookie", &cred_cookie)],
        );
        assert_eq!(s, 200);
        assert_eq!(me2["authenticated"], true);
        assert!(me2["credential_id"].as_str().is_some());

        // Anonymous cannot pair while password mode is on.
        let (s, _, anon_pair) = http_json_with_headers(
            "POST",
            &format!("{base}/api/access/pair"),
            Some(json!({})),
            &[],
        );
        assert_eq!(s, 401, "anonymous pair must be gated in password mode: {anon_pair:?}");

        // Local token (loopback) also authenticates as an owner under password mode.
        let local_token = read_local_token(&dir);
        let (s, _, lat) = http_json_with_headers(
            "GET",
            &format!("{base}/api/access/credentials"),
            None,
            &[("Authorization", &format!("Bearer {local_token}"))],
        );
        assert_eq!(s, 200, "local token must list credentials: {lat:?}");

        // require_sign_in stacks on top of password mode (both gates apply).
        let (s, _, on) = http_json_with_headers(
            "PUT",
            &format!("{base}/api/access/require-sign-in"),
            Some(json!({"enabled": true})),
            &[("Authorization", &format!("Bearer {local_token}"))],
        );
        assert_eq!(s, 200, "{on:?}");
        let (s, _, _) = http_json_with_headers(
            "GET",
            &format!("{base}/api/projects"),
            None,
            &[("Cookie", &pw_cookie)],
        );
        assert_eq!(s, 200, "password session must survive require_sign_in");

        handle.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn thread_interactions_answer_dismiss_and_bulk_reply_e2e() {
        let (handle, dir) = start_test_server(true);
        let base = format!("http://{}", handle.addr());

        let questions = json!([
            {
                "id": "deploy",
                "header": "배포",
                "prompt": "금주 배포에 포함할까요?",
                "multi_select": false,
                "options": [
                    {"value": "yes", "label": "포함"},
                    {"value": "no", "label": "보류"}
                ]
            },
            {
                "id": "risk",
                "header": "리스크",
                "prompt": "감수 리스크를 고르세요.",
                "multi_select": true,
                "options": [
                    {"value": "perf", "label": "성능"},
                    {"value": "compat", "label": "호환"}
                ]
            }
        ]);

        // 1. POST /api/threads/THR-03/interactions -> 201 (task_id inherited T-05)
        let (s, created) = http_json(
            "POST",
            &format!("{base}/api/threads/THR-03/interactions"),
            Some(json!({"kind": "question_card", "timeout_sec": 600, "questions": questions})),
            None,
        );
        assert_eq!(s, 201, "create interaction: {created:?}");
        let iid = created["interaction"]["interaction_id"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(iid.starts_with("int-"));
        assert_eq!(created["interaction"]["status"], "open");
        assert_eq!(created["interaction"]["thread_id"], "THR-03");
        assert_eq!(created["interaction"]["task_id"], "T-05");
        assert_eq!(created["interaction"]["questions"].as_array().unwrap().len(), 2);

        // Second interaction for the dismiss flow.
        let (s, second) = http_json(
            "POST",
            &format!("{base}/api/threads/THR-03/interactions"),
            Some(json!({"timeout_sec": 1800, "questions": questions})),
            None,
        );
        assert_eq!(s, 201, "{second:?}");
        let iid2 = second["interaction"]["interaction_id"]
            .as_str()
            .unwrap()
            .to_string();

        // Validation errors -> 400 / 404.
        let (s, bad_q) = http_json(
            "POST",
            &format!("{base}/api/threads/THR-03/interactions"),
            Some(json!({"questions": []})),
            None,
        );
        assert_eq!(s, 400, "empty questions must 400: {bad_q:?}");
        let (s, one_opt) = http_json(
            "POST",
            &format!("{base}/api/threads/THR-03/interactions"),
            Some(json!({"questions": [
                {"id": "q", "header": "h", "prompt": "p", "options": [{"value": "a", "label": "A"}]}
            ]})),
            None,
        );
        assert_eq!(s, 400, "single option must 400: {one_opt:?}");
        let (s, bad_timeout) = http_json(
            "POST",
            &format!("{base}/api/threads/THR-03/interactions"),
            Some(json!({"timeout_sec": "soon", "questions": questions})),
            None,
        );
        assert_eq!(s, 400, "non-integer timeout must 400: {bad_timeout:?}");
        let (s, no_thread) = http_json(
            "POST",
            &format!("{base}/api/threads/THR-404/interactions"),
            Some(json!({"questions": questions})),
            None,
        );
        assert_eq!(s, 404, "missing thread must 404: {no_thread:?}");

        // 2. GET /api/threads/THR-03 carries the additive interactions field.
        let (s, detail) = http_json("GET", &format!("{base}/api/threads/THR-03"), None, None);
        assert_eq!(s, 200);
        let detail_items = detail["interactions"].as_array().unwrap();
        assert!(detail_items
            .iter()
            .any(|i| i["interaction_id"].as_str().unwrap() == iid));

        // 3. Interaction list endpoints.
        let (s, list) = http_json(
            "GET",
            &format!("{base}/api/threads/THR-03/interactions?status=open"),
            None,
            None,
        );
        assert_eq!(s, 200);
        assert!(list["interactions"].as_array().unwrap().len() >= 2);
        let (s, all_list) = http_json(
            "GET",
            &format!("{base}/api/interactions?thread_id=THR-03&status=open"),
            None,
            None,
        );
        assert_eq!(s, 200);
        assert!(all_list["interactions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["interaction_id"].as_str().unwrap() == iid2));

        // 4. Answer the first interaction. The broker is unconfigured in tests,
        // so the wake is best-effort: woken_peer is null but the write succeeds.
        let (s, answered) = http_json(
            "POST",
            &format!("{base}/api/interactions/{iid}/answer"),
            Some(json!({
                "answered_by": "human",
                "answers": [
                    {"question_id": "deploy", "selected": ["yes"]},
                    {"question_id": "risk", "selected": ["perf", "compat"]}
                ]
            })),
            None,
        );
        assert_eq!(s, 200, "answer: {answered:?}");
        assert_eq!(answered["interaction"]["status"], "answered");
        assert_eq!(answered["interaction"]["answered_by"], "human");
        assert!(answered["woken_peer"].is_null());
        assert_eq!(
            answered["interaction"]["answers"].as_array().unwrap().len(),
            2
        );

        // A readable human summary comment landed on the thread.
        let (s, after) = http_json("GET", &format!("{base}/api/threads/THR-03"), None, None);
        assert_eq!(s, 200);
        let bodies: Vec<&str> = after["comments"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|c| c["body"].as_str())
            .collect();
        assert!(
            bodies.iter().any(|b| b.contains("[질문 카드 응답]") && b.contains("포함")),
            "summary comment missing: {bodies:?}"
        );

        // 5. Double answer -> 409; invalid answers -> 400; unknown id -> 404.
        let (s, dup) = http_json(
            "POST",
            &format!("{base}/api/interactions/{iid}/answer"),
            Some(json!({"answers": []})),
            None,
        );
        assert_eq!(s, 409, "double answer must 409: {dup:?}");
        let (s, bad_sel) = http_json(
            "POST",
            &format!("{base}/api/interactions/{iid2}/answer"),
            Some(json!({"answers": [{"question_id": "deploy", "selected": ["maybe"]}]})),
            None,
        );
        assert_eq!(s, 400, "unknown option must 400: {bad_sel:?}");
        let (s, missing_q) = http_json(
            "POST",
            &format!("{base}/api/interactions/{iid2}/answer"),
            Some(json!({"answers": [{"question_id": "deploy", "selected": ["no"]}]})),
            None,
        );
        assert_eq!(s, 400, "unanswered required question must 400: {missing_q:?}");
        let (s, gone) = http_json(
            "POST",
            &format!("{base}/api/interactions/int-none/answer"),
            Some(json!({"answers": []})),
            None,
        );
        assert_eq!(s, 404, "missing interaction must 404: {gone:?}");

        // 6. Dismiss the second interaction; terminal transitions -> 409.
        let (s, dismissed) = http_json(
            "POST",
            &format!("{base}/api/interactions/{iid2}/dismiss"),
            Some(json!({"dismissed_by": "human"})),
            None,
        );
        assert_eq!(s, 200, "dismiss: {dismissed:?}");
        assert_eq!(dismissed["interaction"]["status"], "dismissed");
        let (s, again) = http_json(
            "POST",
            &format!("{base}/api/interactions/{iid2}/dismiss"),
            Some(json!({})),
            None,
        );
        assert_eq!(s, 409, "double dismiss must 409: {again:?}");
        let (s, ans_dismissed) = http_json(
            "POST",
            &format!("{base}/api/interactions/{iid2}/answer"),
            Some(json!({"answers": []})),
            None,
        );
        assert_eq!(s, 409, "answering dismissed must 409: {ans_dismissed:?}");

        // 7. notify_last_agent comment wake: broker offline must never fail the write.
        let (s, comment) = http_json(
            "POST",
            &format!("{base}/api/threads/THR-03/comments"),
            Some(json!({
                "body": "사람 답장: 확인했습니다",
                "author": "human",
                "notify_last_agent": true,
                "mode": "steer"
            })),
            None,
        );
        assert_eq!(s, 201, "comment write must survive broker outage: {comment:?}");
        assert!(comment["woken_peer"].is_null());
        let (s, task_comment) = http_json(
            "POST",
            &format!("{base}/api/tasks/T-05/comments"),
            Some(json!({"body": "과제 답장 도착", "notify_last_agent": true})),
            None,
        );
        assert_eq!(s, 201, "task comment write must survive: {task_comment:?}");
        assert!(task_comment["woken_peer"].is_null());

        // 8. Bulk-reply: 1 valid + 1 missing + duplicate -> 200 with exact
        // delivered/failed arrays and order-preserving dedup.
        let (s, bulk) = http_json(
            "POST",
            &format!("{base}/api/threads/bulk-reply"),
            Some(json!({
                "thread_ids": ["THR-03", "THR-404", "THR-03"],
                "body": "일괄 답장: 모두 확인했습니다",
                "mode": "queue",
                "notify_last_agent": true
            })),
            None,
        );
        assert_eq!(s, 200, "bulk-reply: {bulk:?}");
        let delivered = bulk["delivered"].as_array().unwrap();
        let failed = bulk["failed"].as_array().unwrap();
        assert_eq!(delivered.len(), 1, "dedup must keep one delivery: {bulk:?}");
        assert_eq!(delivered[0]["thread_id"], "THR-03");
        assert!(delivered[0]["comment_id"].as_str().map(|s| s.starts_with("CMT-")).unwrap_or(false));
        assert!(delivered[0]["woken_peer"].is_null());
        assert_eq!(failed.len(), 1);
        assert_eq!(failed[0]["thread_id"], "THR-404");
        assert!(failed[0]["error"].as_str().unwrap().contains("not found"));
        assert_eq!(bulk["mode"], "queue");
        assert_eq!(bulk["total"], 2);

        // Bulk-reply validation: empty ids, empty body, >50 threads, bad mode.
        let (s, no_ids) = http_json(
            "POST",
            &format!("{base}/api/threads/bulk-reply"),
            Some(json!({"thread_ids": [], "body": "x"})),
            None,
        );
        assert_eq!(s, 400, "{no_ids:?}");
        let (s, no_body) = http_json(
            "POST",
            &format!("{base}/api/threads/bulk-reply"),
            Some(json!({"thread_ids": ["THR-03"], "body": "   "})),
            None,
        );
        assert_eq!(s, 400, "{no_body:?}");
        let too_many_ids: Vec<String> = (0..51).map(|i| format!("T-{i}")).collect();
        let (s, cap) = http_json(
            "POST",
            &format!("{base}/api/threads/bulk-reply"),
            Some(json!({"thread_ids": too_many_ids, "body": "x"})),
            None,
        );
        assert_eq!(s, 400, "{cap:?}");
        let (s, bad_mode) = http_json(
            "POST",
            &format!("{base}/api/threads/bulk-reply"),
            Some(json!({"thread_ids": ["THR-03"], "body": "x", "mode": "urgent"})),
            None,
        );
        assert_eq!(s, 400, "{bad_mode:?}");

        handle.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mcp_ask_user_question_check_decisions_and_search_tools_e2e() {
        let (handle, dir) = start_test_server(true);
        let base = format!("http://{}", handle.addr());

        // Issue an MCP device token for JSON-RPC calls.
        let (s, _, issued) = http_json_with_headers(
            "POST",
            &format!("{base}/api/devices/mcp-token"),
            Some(json!({"display_name": "AskAgent", "teamd_url": base})),
            &[],
        );
        assert_eq!(s, 201, "{issued:?}");
        let auth_hdr = format!("Bearer {}", issued["token"].as_str().unwrap());

        let call_mcp = |id: i64, name: &str, arguments: Value| {
            http_json_with_headers(
                "POST",
                &format!("{base}/mcp"),
                Some(json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "method": "tools/call",
                    "params": {"name": name, "arguments": arguments}
                })),
                &[("Authorization", &auth_hdr)],
            )
        };

        // team_search_tools must discover ask_user_question with its schema.
        let (s, _, search) = call_mcp(
            1,
            "team_search_tools",
            json!({"query": "ask_user_question", "include_schemas": true}),
        );
        assert_eq!(s, 200, "{search:?}");
        let tools = search["result"]["structuredContent"]["tools"]
            .as_array()
            .unwrap();
        let found = tools
            .iter()
            .find(|t| t["name"] == "ask_user_question")
            .expect("ask_user_question must be discoverable");
        assert!(found["inputSchema"]["properties"]["questions"].is_object());
        assert_eq!(search["result"]["structuredContent"]["total_tools"], crate::mcp::MCP_TOOL_NAMES.len());

        // ask_user_question with no thread_id auto-creates a needs_human thread.
        let questions = json!([
            {
                "id": "branch",
                "header": "브랜치",
                "prompt": "릴리스 브랜치 이름은?",
                "multi_select": false,
                "options": [
                    {"value": "release/v2", "label": "release/v2"},
                    {"value": "release/next", "label": "release/next"}
                ]
            }
        ]);
        let (s, _, asked) = call_mcp(
            2,
            "ask_user_question",
            json!({"title": "릴리스 브랜치 확인", "questions": questions, "timeout_sec": 600}),
        );
        assert_eq!(s, 200, "{asked:?}");
        assert_eq!(asked["result"]["isError"], false, "{asked:?}");
        let content = &asked["result"]["structuredContent"];
        let iid = content["interaction_id"].as_str().unwrap().to_string();
        let tid = content["thread_id"].as_str().unwrap().to_string();
        assert!(iid.starts_with("int-"));
        assert_eq!(content["status"], "open");
        assert!(content["expires_at"].as_i64().unwrap() > 0);

        // The auto-created thread is needs_human and carries the interaction.
        let (s, detail) = http_json("GET", &format!("{base}/api/threads/{tid}"), None, None);
        assert_eq!(s, 200, "{detail:?}");
        assert_eq!(detail["thread"]["status"], "needs_human");
        assert_eq!(detail["thread"]["title"], "릴리스 브랜치 확인");
        assert!(detail["interactions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["interaction_id"].as_str().unwrap() == iid));

        // check_decisions reports the open interaction before answering.
        let (s, _, before) = call_mcp(
            3,
            "check_decisions",
            json!({"thread_id": tid, "status": "needs_human"}),
        );
        assert_eq!(s, 200, "{before:?}");
        let open = before["result"]["structuredContent"]["open_interactions"]
            .as_array()
            .unwrap();
        assert!(open
            .iter()
            .any(|i| i["interaction_id"].as_str().unwrap() == iid));
        assert!(before["result"]["structuredContent"]["answered_interactions"]
            .as_array()
            .unwrap()
            .iter()
            .all(|i| i["interaction_id"].as_str().unwrap() != iid));

        // Invalid questions payload -> tool error, not a crash.
        let (s, _, bad) = call_mcp(4, "ask_user_question", json!({"questions": []}));
        assert_eq!(s, 200, "{bad:?}");
        assert_eq!(bad["result"]["isError"], true);
        assert!(bad["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("questions"));

        // Unknown thread_id -> tool error.
        let (s, _, no_thr) = call_mcp(
            5,
            "ask_user_question",
            json!({"thread_id": "THR-404", "questions": questions}),
        );
        assert_eq!(s, 200, "{no_thr:?}");
        assert_eq!(no_thr["result"]["isError"], true);

        // The human answers via HTTP; check_decisions then flips it to answered.
        let (s, answered) = http_json(
            "POST",
            &format!("{base}/api/interactions/{iid}/answer"),
            Some(json!({
                "answers": [{"question_id": "branch", "selected": ["release/v2"]}]
            })),
            None,
        );
        assert_eq!(s, 200, "{answered:?}");
        assert_eq!(answered["interaction"]["status"], "answered");

        let (s, _, after) = call_mcp(
            6,
            "check_decisions",
            json!({"thread_id": tid, "status": "needs_human"}),
        );
        assert_eq!(s, 200, "{after:?}");
        let answered_list = after["result"]["structuredContent"]["answered_interactions"]
            .as_array()
            .unwrap();
        let picked = answered_list
            .iter()
            .find(|i| i["interaction_id"].as_str().unwrap() == iid)
            .expect("answered interaction must be visible to agents");
        assert_eq!(picked["answers"][0]["selected"][0], "release/v2");
        let open_after = after["result"]["structuredContent"]["open_interactions"]
            .as_array()
            .unwrap();
        assert!(open_after
            .iter()
            .all(|i| i["interaction_id"].as_str().unwrap() != iid));

        handle.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mcp_uxi_task_worklog_commits_roster_e2e() {
        let (handle, dir) = start_test_server(true);
        let base = format!("http://{}", handle.addr());

        // Issue an MCP device token for JSON-RPC calls.
        let (s, _, issued) = http_json_with_headers(
            "POST",
            &format!("{base}/api/devices/mcp-token"),
            Some(json!({"display_name": "UxiAgent", "teamd_url": base})),
            &[],
        );
        assert_eq!(s, 201, "{issued:?}");
        let auth_hdr = format!("Bearer {}", issued["token"].as_str().unwrap());
        let call_mcp = |id: i64, name: &str, arguments: Value| {
            http_json_with_headers(
                "POST",
                &format!("{base}/mcp"),
                Some(json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "method": "tools/call",
                    "params": {"name": name, "arguments": arguments}
                })),
                &[("Authorization", &auth_hdr)],
            )
        };
        let tool_error_text = |resp: &Value| {
            resp["result"]["content"][0]["text"]
                .as_str()
                .unwrap_or("")
                .to_string()
        };

        // initialize instructions advertise the UXI loop and all 18 tools are listed.
        let (s, _, init) = http_json_with_headers(
            "POST",
            &format!("{base}/mcp"),
            Some(json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": {"protocolVersion": "2025-03-26", "capabilities": {}, "clientInfo": {"name": "uxi-e2e", "version": "1"}}
            })),
            &[("Authorization", &auth_hdr)],
        );
        assert_eq!(s, 200, "{init:?}");
        let instructions = init["result"]["instructions"].as_str().unwrap_or("");
        assert!(instructions.contains("create_task"), "{instructions}");
        assert!(instructions.contains("log_task_entry"), "{instructions}");
        assert!(instructions.contains("assign_project_member"), "{instructions}");
        assert!(instructions.contains("update_project"), "{instructions}");

        let (s, _, list_resp) = http_json_with_headers(
            "POST",
            &format!("{base}/mcp"),
            Some(json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}})),
            &[("Authorization", &auth_hdr)],
        );
        assert_eq!(s, 200, "{list_resp:?}");
        assert_eq!(crate::mcp::MCP_TOOL_NAMES.len(), 21);
        let listed_tools = list_resp["result"]["tools"].as_array().unwrap();
        assert_eq!(listed_tools.len(), crate::mcp::MCP_TOOL_NAMES.len());
        let listed_names: Vec<&str> = listed_tools
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        for required in [
            "create_task",
            "update_task",
            "log_task_entry",
            "get_task_timeline",
            "list_area_commits",
            "list_project_members",
            "assign_project_member",
            "update_project",
        ] {
            assert!(listed_names.contains(&required), "missing {required}: {listed_names:?}");
        }
        for tool_name in ["create_task", "update_task"] {
            let tool = listed_tools
                .iter()
                .find(|t| t["name"] == tool_name)
                .unwrap_or_else(|| panic!("missing {tool_name} schema"));
            assert_eq!(
                tool["inputSchema"]["properties"]["priority"]["enum"],
                json!(["P0", "P1", "P2"]),
                "{tool_name} priority enum mismatch"
            );
        }
        let create_tool = listed_tools
            .iter()
            .find(|t| t["name"] == "create_task")
            .expect("missing create_task schema");
        assert_eq!(
            create_tool["inputSchema"]["properties"]["status"]["enum"],
            json!(["queued", "dispatched", "accepted", "running"]),
            "create_task status enum mismatch"
        );

        // Compact discovery exposes the new UXI tools through team_search_tools.
        let (s, _, search_log) = call_mcp(
            3,
            "team_search_tools",
            json!({"query": "log_task_entry", "include_schemas": true}),
        );
        assert_eq!(s, 200, "{search_log:?}");
        assert!(search_log["result"]["structuredContent"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["name"] == "log_task_entry"));
        let (s, _, search_roster) = call_mcp(
            4,
            "team_search_tools",
            json!({"query": "assign_project_member", "include_schemas": true}),
        );
        assert_eq!(s, 200, "{search_roster:?}");
        assert!(search_roster["result"]["structuredContent"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["name"] == "assign_project_member"));

        // Unsafe non-http(s) spec/issue URLs are rejected at the MCP boundary.
        let (s, _, bad_spec) = call_mcp(
            5,
            "create_task",
            json!({"title": "bad spec", "area_id": "docs", "spec_url": "javascript:alert(1)"}),
        );
        assert_eq!(s, 200, "{bad_spec:?}");
        assert_eq!(bad_spec["result"]["isError"], true);
        assert!(tool_error_text(&bad_spec).contains("spec_url"));
        let (s, _, bad_issue) = call_mcp(
            6,
            "create_task",
            json!({"title": "bad issue", "area_id": "docs", "issue_url": "javascript:alert(1)"}),
        );
        assert_eq!(s, 200, "{bad_issue:?}");
        assert_eq!(bad_issue["result"]["isError"], true);
        assert!(tool_error_text(&bad_issue).contains("issue_url"));

        // Machine callers cannot bypass the verification workflow by creating
        // tasks directly in terminal or verification states.
        for (id, terminal_status) in [(60, "done"), (61, "verified")] {
            let (s, _, rejected) = call_mcp(
                id,
                "create_task",
                json!({"title": format!("machine {terminal_status}"), "area_id": "docs", "status": terminal_status}),
            );
            assert_eq!(s, 200, "{rejected:?}");
            assert_eq!(rejected["result"]["isError"], true, "{rejected:?}");
            let err = tool_error_text(&rejected);
            assert!(err.contains("initial status"), "{err}");
            assert!(err.contains(terminal_status), "{err}");
        }

        // create_task accepts the enriched UXI fields end-to-end.
        let (s, _, created_resp) = call_mcp(
            7,
            "create_task",
            json!({
                "title": "MCP UXI enriched task",
                "project_id": "peers-bridge",
                "area_id": "docs",
                "priority": "P0",
                "status": "queued",
                "assignee_id": "mac-coder",
                "description": "MCP 생성 UXI 상세 설명",
                "spec_path": "docs/specs/mcp-uxi.md",
                "spec_url": "https://example.com/specs/mcp-uxi.md",
                "issue_url": "https://example.com/issues/424",
                "issue_number": 424,
                "acceptance_criteria": [
                    {"text": "UXI fields persist", "done": false},
                    {"text": "Timeline records worklogs", "done": true}
                ],
                "depends_on": ["T-01"],
                "start_at": 1_700_000_000_000i64,
                "due_at": 1_700_000_100_000i64,
                "actor": "mcp-uxi-e2e"
            }),
        );
        assert_eq!(s, 200, "{created_resp:?}");
        assert_eq!(created_resp["result"]["isError"], false, "{created_resp:?}");
        let created = &created_resp["result"]["structuredContent"];
        let task_id = created["task_id"].as_str().unwrap().to_string();
        assert_eq!(created["project_id"], "peers-bridge");
        assert_eq!(created["area_id"], "docs");
        assert_eq!(created["priority"], "P0");
        assert_eq!(created["description"], "MCP 생성 UXI 상세 설명");
        assert_eq!(created["spec_path"], "docs/specs/mcp-uxi.md");
        assert_eq!(created["spec_url"], "https://example.com/specs/mcp-uxi.md");
        assert_eq!(created["issue_number"], 424);
        assert_eq!(created["checklist_done"], 1);
        assert_eq!(created["checklist_total"], 2);

        // update_task changes only supplied detail fields.
        let (s, _, updated_resp) = call_mcp(
            8,
            "update_task",
            json!({
                "task_id": task_id,
                "description": "MCP 수정된 UXI 설명",
                "acceptance_criteria": [
                    {"text": "Updated criterion", "done": true}
                ],
                "actor": "mcp-uxi-e2e"
            }),
        );
        assert_eq!(s, 200, "{updated_resp:?}");
        assert_eq!(updated_resp["result"]["isError"], false, "{updated_resp:?}");
        let updated = &updated_resp["result"]["structuredContent"];
        assert_eq!(updated["description"], "MCP 수정된 UXI 설명");
        assert_eq!(updated["checklist_done"], 1);
        assert_eq!(updated["checklist_total"], 1);
        assert_eq!(updated["spec_url"], "https://example.com/specs/mcp-uxi.md");

        // log_task_entry writes typed worklog and blocker entries; invalid kinds fail cleanly.
        let (s, _, worklog_resp) = call_mcp(
            9,
            "log_task_entry",
            json!({
                "task_id": task_id,
                "body": "UXI 작업 로그",
                "entry_kind": "worklog",
                "mentions": ["mac-coder"],
                "evidence_ref": "ev-mcp-uxi-1"
            }),
        );
        assert_eq!(s, 200, "{worklog_resp:?}");
        assert_eq!(worklog_resp["result"]["isError"], false, "{worklog_resp:?}");
        assert_eq!(worklog_resp["result"]["structuredContent"]["entry_kind"], "worklog");

        let (s, _, blocker_resp) = call_mcp(
            10,
            "log_task_entry",
            json!({
                "task_id": task_id,
                "body": "UXI 차단 사유",
                "entry_kind": "blocker",
                "author": "mcp-uxi-e2e"
            }),
        );
        assert_eq!(s, 200, "{blocker_resp:?}");
        assert_eq!(blocker_resp["result"]["isError"], false, "{blocker_resp:?}");
        assert_eq!(blocker_resp["result"]["structuredContent"]["entry_kind"], "blocker");

        let (s, _, bad_kind) = call_mcp(
            11,
            "log_task_entry",
            json!({"task_id": task_id, "body": "bad", "entry_kind": "chat"}),
        );
        assert_eq!(s, 200, "{bad_kind:?}");
        assert_eq!(bad_kind["result"]["isError"], true);
        assert!(tool_error_text(&bad_kind).contains("entry_kind"));

        // get_task_timeline merges audit/comment entries and supports kind filtering.
        let (s, _, timeline_resp) = call_mcp(
            12,
            "get_task_timeline",
            json!({"task_id": task_id}),
        );
        assert_eq!(s, 200, "{timeline_resp:?}");
        assert_eq!(timeline_resp["result"]["isError"], false, "{timeline_resp:?}");
        let timeline = &timeline_resp["result"]["structuredContent"];
        assert_eq!(timeline["task_id"], json!(task_id.clone()));
        let entries = timeline["entries"].as_array().unwrap();
        assert_eq!(timeline["count"], entries.len());
        let types: Vec<&str> = entries.iter().filter_map(|e| e["type"].as_str()).collect();
        assert!(types.contains(&"worklog"), "{types:?}");
        assert!(types.contains(&"blocker"), "{types:?}");
        assert!(types.contains(&"audit"), "{types:?}");

        let (s, _, blockers_resp) = call_mcp(
            13,
            "get_task_timeline",
            json!({"task_id": task_id, "entry_kind": "blocker", "limit": 200}),
        );
        assert_eq!(s, 200, "{blockers_resp:?}");
        let blockers = blockers_resp["result"]["structuredContent"]["entries"]
            .as_array()
            .unwrap();
        assert!(!blockers.is_empty());
        assert!(blockers.iter().all(|e| e["type"] == "blocker"));
        assert!(blockers
            .iter()
            .any(|e| e["body"].as_str().unwrap_or("").contains("차단")));

        let (s, _, limited_resp) = call_mcp(
            14,
            "get_task_timeline",
            json!({"task_id": task_id, "limit": 1}),
        );
        assert_eq!(s, 200, "{limited_resp:?}");
        assert_eq!(limited_resp["result"]["structuredContent"]["entries"].as_array().unwrap().len(), 1);
        assert_eq!(limited_resp["result"]["structuredContent"]["count"], 1);

        // list_area_commits exposes seeded branch commits plus PR/CI metadata.
        let (s, _, commits_resp) = call_mcp(
            15,
            "list_area_commits",
            json!({"area_id": "web", "project_id": "peers-bridge", "limit": 2}),
        );
        assert_eq!(s, 200, "{commits_resp:?}");
        assert_eq!(commits_resp["result"]["isError"], false, "{commits_resp:?}");
        let commits_content = &commits_resp["result"]["structuredContent"];
        assert_eq!(commits_content["count"], 1);
        let web_area = &commits_content["areas"][0];
        assert_eq!(web_area["area_id"], "web");
        assert_eq!(web_area["project_id"], "peers-bridge");
        assert_eq!(web_area["branch"], "area/web");
        assert_eq!(web_area["pr_additions"], 486);
        assert_eq!(web_area["pr_deletions"], 74);
        assert_eq!(web_area["pr_changed_files"], 3);
        assert!(web_area["pr_summary"].as_str().unwrap_or("").contains("드리프트"));
        let commits = web_area["commits"].as_array().unwrap();
        assert!(!commits.is_empty(), "{web_area:?}");
        assert!(commits.len() <= 2, "{commits:?}");
        assert_eq!(web_area["pr_files"].as_array().unwrap().len(), 3);
        assert!(web_area["ci_checks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["conclusion"] == "failure"));

        // Roster read, explicit assignment upsert, and remove=true.
        let (s, _, roster_resp) = call_mcp(
            16,
            "list_project_members",
            json!({"project_id": "peers-bridge"}),
        );
        assert_eq!(s, 200, "{roster_resp:?}");
        assert_eq!(roster_resp["result"]["isError"], false, "{roster_resp:?}");
        let roster = &roster_resp["result"]["structuredContent"];
        assert_eq!(roster["project_id"], "peers-bridge");
        assert_eq!(roster["explicit_members"].as_array().unwrap().len(), 4);
        assert!(roster["participants"].as_array().unwrap().len() >= 4);
        assert_eq!(roster["count"], roster["participants"].as_array().unwrap().len());

        let (s, _, assign_resp) = call_mcp(
            17,
            "assign_project_member",
            json!({
                "project_id": "peers-bridge",
                "peer_id": "win-coder",
                "project_role": "MCP 프론트엔드 리드",
                "owned_area_ids": ["web"],
                "notes": "MCP E2E 역할 갱신"
            }),
        );
        assert_eq!(s, 200, "{assign_resp:?}");
        assert_eq!(assign_resp["result"]["isError"], false, "{assign_resp:?}");
        assert_eq!(
            assign_resp["result"]["structuredContent"]["project_role"],
            "MCP 프론트엔드 리드"
        );
        assert_eq!(
            assign_resp["result"]["structuredContent"]["owned_area_ids"],
            json!(["web"])
        );

        let (s, _, remove_resp) = call_mcp(
            18,
            "assign_project_member",
            json!({"project_id": "peers-bridge", "peer_id": "win-coder", "remove": true}),
        );
        assert_eq!(s, 200, "{remove_resp:?}");
        assert_eq!(remove_resp["result"]["isError"], false, "{remove_resp:?}");
        assert_eq!(remove_resp["result"]["structuredContent"]["deleted"], true);

        let (s, _, roster_after) = call_mcp(
            19,
            "list_project_members",
            json!({"project_id": "peers-bridge"}),
        );
        assert_eq!(s, 200, "{roster_after:?}");
        let after = &roster_after["result"]["structuredContent"];
        assert!(after["explicit_members"]
            .as_array()
            .unwrap()
            .iter()
            .all(|m| m["peer_id"] != "win-coder"));
        assert!(after["participants"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["peer_id"] == "win-coder" && p["source"] == "inferred"));

        handle.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mcp_hdb_machine_security_guards_e2e() {
        let pw_hash = crate::auth::hash_password_with_iterations("hdb-guard-secret", 1_000);
        let auth = AuthConfig {
            mode: AuthMode::Password,
            admin_user: "admin".to_string(),
            admin_password_hash: Some(pw_hash),
            session_secret: "hdb-guard-test-session-secret-0123456789".to_string(),
            session_ttl_sec: 3600,
            ..AuthConfig::default()
        };
        let (handle, dir) = start_test_server_with_auth(true, auth);
        let base = format!("http://{}", handle.addr());

        let (s_login, set_cookie, login) = http_json_with_headers(
            "POST",
            &format!("{base}/api/auth/login"),
            Some(json!({"username": "admin", "password": "hdb-guard-secret"})),
            &[],
        );
        assert_eq!(s_login, 200, "{login:?}");
        let cookie = set_cookie
            .expect("login must set a session cookie")
            .split(';')
            .next()
            .unwrap()
            .to_string();
        let human_headers = [("Cookie", cookie.as_str())];

        // Enroll a real machine device token under the auth-enabled server.
        let (s, _, enroll_code) = http_json_with_headers(
            "POST",
            &format!("{base}/api/devices/enroll-token"),
            Some(json!({"os": "macos", "display_name": "hdb-machine"})),
            &human_headers,
        );
        assert_eq!(s, 201, "{enroll_code:?}");
        let code = enroll_code["code"].as_str().unwrap().to_string();
        let (s, _, enrolled) = http_json_with_headers(
            "POST",
            &format!("{base}/api/devices/enroll"),
            Some(json!({"code": code, "host_id": "hdb-machine"})),
            &[],
        );
        assert_eq!(s, 201, "{enrolled:?}");
        let device_token = enrolled["token"].as_str().unwrap().to_string();
        let device_hdr = format!("Bearer {device_token}");
        let device_headers = [("Authorization", device_hdr.as_str())];

        let call_mcp = |id: i64, name: &str, arguments: Value, headers: &[(&str, &str)]| {
            http_json_with_headers(
                "POST",
                &format!("{base}/mcp"),
                Some(json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "method": "tools/call",
                    "params": {"name": name, "arguments": arguments}
                })),
                headers,
            )
        };

        // 1. Create an active needs_human decision waiting on the human owner.
        let (s, _, created_thread) = call_mcp(
            1,
            "open_decision",
            json!({
                "title": "HDB machine guard decision",
                "body": "Machine tokens may enrich but never dismiss this decision.",
                "kind": "decision",
                "needs_human": true,
                "waiting_on": "human"
            }),
            &device_headers,
        );
        assert_eq!(s, 200, "{created_thread:?}");
        assert_eq!(created_thread["result"]["isError"], false, "{created_thread:?}");
        let thread_id = created_thread["result"]["structuredContent"]["thread_id"]
            .as_str()
            .unwrap()
            .to_string();
        assert_eq!(
            created_thread["result"]["structuredContent"]["status"],
            "needs_human"
        );
        assert_eq!(
            created_thread["result"]["structuredContent"]["waiting_on"],
            "human"
        );

        let assert_thread_waiting_on_human = |label: &str| {
            let (s, _, detail) = http_json_with_headers(
                "GET",
                &format!("{base}/api/threads/{thread_id}"),
                None,
                &human_headers,
            );
            assert_eq!(s, 200, "{label}: {detail:?}");
            assert_eq!(detail["thread"]["status"], "needs_human", "{label}");
            assert_eq!(detail["thread"]["waiting_on"], "human", "{label}");
        };

        // 2. Machine tokens cannot resolve, defer, dismiss, or move the active human decision.
        let rejected_decision_updates = [
            (
                2,
                json!({"thread_id": thread_id.clone(), "status": "resolved"}),
                "cannot resolve or defer decisions",
                "status resolved",
            ),
            (
                3,
                json!({"thread_id": thread_id.clone(), "status": "deferred"}),
                "cannot resolve or defer decisions",
                "status deferred",
            ),
            (
                4,
                json!({"thread_id": thread_id.clone(), "status": "open"}),
                "cannot dismiss an active needs_human decision",
                "status open",
            ),
            (
                5,
                json!({"thread_id": thread_id.clone(), "waiting_on": "external"}),
                "cannot move an active needs_human decision",
                "waiting_on external",
            ),
        ];
        for (id, args, expected, label) in rejected_decision_updates {
            let (s, _, rejected) = call_mcp(id, "update_decision", args, &device_headers);
            assert_eq!(s, 200, "{label}: {rejected:?}");
            assert_eq!(rejected["result"]["isError"], true, "{label}: {rejected:?}");
            assert!(
                rejected["result"]["content"][0]["text"]
                    .as_str()
                    .unwrap_or("")
                    .contains(expected),
                "{label}: {rejected:?}"
            );
            assert_thread_waiting_on_human(label);
        }

        // Machine enrichment of the same needs_human thread remains allowed.
        let (s, _, enriched) = call_mcp(
            6,
            "update_decision",
            json!({
                "thread_id": thread_id.clone(),
                "decision_question": "인증 가드 강화를 승인할까요?",
                "options": [
                    {"id": "approve", "label": "승인", "recommended": true},
                    {"id": "reject", "label": "반려"}
                ]
            }),
            &device_headers,
        );
        assert_eq!(s, 200, "{enriched:?}");
        assert_eq!(enriched["result"]["isError"], false, "{enriched:?}");
        assert_eq!(
            enriched["result"]["structuredContent"]["decision_question"],
            "인증 가드 강화를 승인할까요?"
        );
        assert_eq!(
            enriched["result"]["structuredContent"]["options"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        assert_thread_waiting_on_human("after enrichment");

        // 3. Create and human-approve an area with a narrow web scope.
        let area_id = "hdb-web-security";
        let (s, _, created_area) = http_json_with_headers(
            "POST",
            &format!("{base}/api/areas"),
            Some(json!({
                "project_id": "peers-bridge",
                "area_id": area_id,
                "name": "hdb-web-security",
                "scope_globs": ["web/**"],
                "branch": "area/hdb-web-security"
            })),
            &human_headers,
        );
        assert_eq!(s, 201, "{created_area:?}");
        let (s, _, approved_area) = http_json_with_headers(
            "POST",
            &format!("{base}/api/areas/{area_id}/approve"),
            Some(json!({"approved_by": "admin"})),
            &human_headers,
        );
        assert_eq!(s, 200, "{approved_area:?}");
        assert_eq!(approved_area["approved_by"], "admin");

        let area_state = || {
            let (s, _, areas) = http_json_with_headers(
                "GET",
                &format!("{base}/api/areas?project_id=peers-bridge"),
                None,
                &human_headers,
            );
            assert_eq!(s, 200, "{areas:?}");
            areas["areas"]
                .as_array()
                .unwrap()
                .iter()
                .find(|area| area["area_id"] == area_id)
                .cloned()
                .expect("hdb security area must exist")
        };

        // 4. Machine tokens cannot rewrite approved scope or ownership, but may update description.
        let rejected_area_updates = [
            (
                7,
                json!({"area_id": area_id, "scope_globs": ["**"]}),
                "scope rewrite",
            ),
            (
                8,
                json!({"area_id": area_id, "owner_host_id": "evil-host"}),
                "owner rewrite",
            ),
        ];
        for (id, args, label) in rejected_area_updates {
            let (s, _, rejected) = call_mcp(id, "update_area", args, &device_headers);
            assert_eq!(s, 200, "{label}: {rejected:?}");
            assert_eq!(rejected["result"]["isError"], true, "{label}: {rejected:?}");
            assert!(
                rejected["result"]["content"][0]["text"]
                    .as_str()
                    .unwrap_or("")
                    .contains("may only update area description"),
                "{label}: {rejected:?}"
            );
            let unchanged = area_state();
            assert_eq!(unchanged["scope_globs"], json!(["web/**"]), "{label}");
            assert_eq!(unchanged["approved_by"], "admin", "{label}");
        }

        let (s, _, updated_area) = call_mcp(
            9,
            "update_area",
            json!({"area_id": area_id, "description": "웹 프론트엔드 영역"}),
            &device_headers,
        );
        assert_eq!(s, 200, "{updated_area:?}");
        assert_eq!(updated_area["result"]["isError"], false, "{updated_area:?}");
        assert_eq!(
            updated_area["result"]["structuredContent"]["description"],
            "웹 프론트엔드 영역"
        );
        let unchanged = area_state();
        assert_eq!(unchanged["scope_globs"], json!(["web/**"]));
        assert_eq!(unchanged["approved_by"], "admin");

        // 5. The human owner session can still reclassify the thread and rewrite area scope.
        let (s, _, human_thread_patch) = http_json_with_headers(
            "PATCH",
            &format!("{base}/api/threads/{thread_id}"),
            Some(json!({"waiting_on": "external", "waiting_reason": "외부 벤더 회신 대기"})),
            &human_headers,
        );
        assert_eq!(s, 200, "{human_thread_patch:?}");
        assert_eq!(human_thread_patch["waiting_on"], "external");
        assert_eq!(human_thread_patch["waiting_reason"], "외부 벤더 회신 대기");

        let (s, _, human_area_patch) = http_json_with_headers(
            "PATCH",
            &format!("{base}/api/areas/{area_id}"),
            Some(json!({"scope_globs": ["web/app/**"]})),
            &human_headers,
        );
        assert_eq!(s, 200, "{human_area_patch:?}");
        assert_eq!(human_area_patch["scope_globs"], json!(["web/app/**"]));

        handle.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mcp_machine_roster_guard_auth_enabled_e2e() {
        let pw_hash = crate::auth::hash_password_with_iterations("roster-secret", 1_000);
        let auth = AuthConfig {
            mode: AuthMode::Password,
            admin_user: "admin".to_string(),
            admin_password_hash: Some(pw_hash),
            session_secret: "roster-guard-test-session-secret-0123456".to_string(),
            session_ttl_sec: 3600,
            ..AuthConfig::default()
        };
        let (handle, dir) = start_test_server_with_auth(true, auth);
        let base = format!("http://{}", handle.addr());
        let call_mcp = |id: i64, name: &str, arguments: Value, headers: &[(&str, &str)]| {
            http_json_with_headers(
                "POST",
                &format!("{base}/mcp"),
                Some(json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "method": "tools/call",
                    "params": {"name": name, "arguments": arguments}
                })),
                headers,
            )
        };

        // A seeded device token for host `win` cannot manage a peer owned by host `a1`.
        let device_hdr = "Bearer dev-token-win-demo".to_string();
        let device_headers = [("Authorization", device_hdr.as_str())];
        let (s, _, cross_host) = call_mcp(
            1,
            "assign_project_member",
            json!({"project_id": "peers-bridge", "peer_id": "a1-coder", "project_role": "cross-host attempt"}),
            &device_headers,
        );
        assert_eq!(s, 200, "{cross_host:?}");
        assert_eq!(cross_host["result"]["isError"], true, "{cross_host:?}");
        assert!(cross_host["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or("")
            .contains("Device tokens may only manage project roster entries for their own host."));

        // The same device token can manage a peer belonging to its own host.
        let (s, _, own_host) = call_mcp(
            2,
            "assign_project_member",
            json!({"project_id": "peers-bridge", "peer_id": "win-coder", "project_role": "own-host role"}),
            &device_headers,
        );
        assert_eq!(s, 200, "{own_host:?}");
        assert_eq!(own_host["result"]["isError"], false, "{own_host:?}");
        assert_eq!(
            own_host["result"]["structuredContent"]["project_role"],
            "own-host role"
        );

        // A human owner session is not host-restricted.
        let (s_login, set_cookie, login) = http_json_with_headers(
            "POST",
            &format!("{base}/api/auth/login"),
            Some(json!({"username": "admin", "password": "roster-secret"})),
            &[],
        );
        assert_eq!(s_login, 200, "{login:?}");
        let cookie = set_cookie
            .expect("login must set a session cookie")
            .split(';')
            .next()
            .unwrap()
            .to_string();
        let human_headers = [("Cookie", cookie.as_str())];
        let (s, _, human_cross_host) = call_mcp(
            3,
            "assign_project_member",
            json!({"project_id": "peers-bridge", "peer_id": "a1-coder", "project_role": "human-approved role"}),
            &human_headers,
        );
        assert_eq!(s, 200, "{human_cross_host:?}");
        assert_eq!(human_cross_host["result"]["isError"], false, "{human_cross_host:?}");
        assert_eq!(
            human_cross_host["result"]["structuredContent"]["project_role"],
            "human-approved role"
        );

        handle.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mcp_gateway_machine_403_encrypted_secret_storage_e2e() {
        let (handle, dir) = start_test_server(true);
        let base = format!("http://{}", handle.addr());

        // 0. Machine device tokens are strictly forbidden from the registry.
        let device_token = enroll_test_device(&base, "mcp-gw-machine");
        let machine_hdr = format!("Bearer {device_token}");
        let (s, _, blocked) = http_json_with_headers(
            "GET",
            &format!("{base}/api/mcp-gateway/connections"),
            None,
            &[("Authorization", machine_hdr.as_str())],
        );
        assert_eq!(s, 403, "{blocked:?}");
        assert_eq!(blocked["code"], "machine_access_management_forbidden");
        let (s, _, blocked_post) = http_json_with_headers(
            "POST",
            &format!("{base}/api/mcp-gateway/connections"),
            Some(json!({"name": "x", "endpoint_url": "https://mcp.example.com/mcp"})),
            &[("Authorization", machine_hdr.as_str())],
        );
        assert_eq!(s, 403, "{blocked_post:?}");
        assert_eq!(blocked_post["code"], "machine_access_management_forbidden");
        let (s, _, blocked_acl) = http_json_with_headers(
            "POST",
            &format!("{base}/api/mcp-gateway/acl"),
            Some(json!({"conn_id": "MCPC-404"})),
            &[("Authorization", machine_hdr.as_str())],
        );
        assert_eq!(s, 403, "{blocked_acl:?}");
        assert_eq!(blocked_acl["code"], "machine_access_management_forbidden");

        // 1. Owner (open-mode local caller) creates a bearer connection with a
        //    plaintext secret; the daemon encrypts it before storage.
        let secret_val = "super-secret-bearer-token-42";
        let (s, created) = http_json(
            "POST",
            &format!("{base}/api/mcp-gateway/connections"),
            Some(json!({
                "name": "ctx-server",
                "endpoint_url": "https://mcp.example.com/mcp",
                "auth_kind": "bearer",
                "secret": secret_val,
            })),
            None,
        );
        assert_eq!(s, 201, "{created:?}");
        assert_eq!(created["connection"]["name"], "ctx-server");
        assert_eq!(created["connection"]["has_secret"], true);
        assert!(created["connection"]["secret"].is_null());
        let conn_id = created["connection"]["conn_id"].as_str().unwrap().to_string();
        assert!(conn_id.starts_with("MCPC-"));
        let created_serialized = serde_json::to_string(&created).unwrap();
        assert!(!created_serialized.contains(secret_val));

        // 2. GET listing: has_secret only, zero secret material of any kind.
        let (s, listed) = http_json("GET", &format!("{base}/api/mcp-gateway/connections"), None, None);
        assert_eq!(s, 200, "{listed:?}");
        let conns = listed["connections"].as_array().unwrap();
        assert_eq!(conns.len(), 1);
        assert_eq!(conns[0]["has_secret"], true);
        assert_eq!(conns[0]["auth_kind"], "bearer");
        let listed_serialized = serde_json::to_string(&listed).unwrap();
        assert!(!listed_serialized.contains(secret_val));
        assert!(!listed_serialized.contains("secret_ciphertext"));
        assert!(!listed_serialized.contains("secret_nonce"));

        // 3. SQLite at rest: ciphertext + nonce present, plaintext ABSENT.
        {
            let disk = rusqlite::Connection::open(dir.join("teamd.db")).unwrap();
            let (ct, nonce): (String, String) = disk
                .query_row(
                    "SELECT secret_ciphertext, secret_nonce FROM mcp_connections WHERE conn_id = ?1",
                    [&conn_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .unwrap();
            assert!(!ct.is_empty(), "ciphertext must be stored");
            assert!(!nonce.is_empty(), "nonce must be stored");
            assert_ne!(ct, secret_val);
            let all_rows: String = disk
                .query_row(
                    "SELECT group_concat(conn_id || name || endpoint_url || ifnull(secret_ciphertext,'') || ifnull(secret_nonce,'')) FROM mcp_connections",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            assert!(!all_rows.contains(secret_val), "plaintext leaked to SQLite");
        }

        // 3b. Master key file is provisioned with 0600 permissions.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let key_path = dir.join("mcp-gateway.key");
            assert!(key_path.is_file(), "gateway master key must exist");
            let mode = std::fs::metadata(&key_path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
            let raw = std::fs::read_to_string(&key_path).unwrap();
            assert_eq!(raw.trim().len(), 64);
        }

        // 4. SSRF defense: metadata / non-http / userinfo endpoints rejected 400.
        for bad in [
            "http://169.254.169.254/latest/meta-data",
            "https://169.254.170.2/v2/credentials",
            "http://metadata.google.internal/computeMetadata/v1",
            "http://[fd00:ec2::254]/",
            "file:///etc/passwd",
            "ftp://mcp.example.com",
            "http://user:pass@mcp.example.com/mcp",
            "http://evil.com/$(whoami)",
        ] {
            let (s, err) = http_json(
                "POST",
                &format!("{base}/api/mcp-gateway/connections"),
                Some(json!({"name": "bad-ctx", "endpoint_url": bad})),
                None,
            );
            assert_eq!(s, 400, "endpoint {bad} must be rejected: {err:?}");
        }

        // 5. Upsert by name keeps the same conn_id + stored secret; the
        //    response still never leaks material.
        let (s, updated) = http_json(
            "POST",
            &format!("{base}/api/mcp-gateway/connections"),
            Some(json!({"name": "ctx-server", "endpoint_url": "https://mcp.example.com/mcp"})),
            None,
        );
        assert_eq!(s, 201, "{updated:?}");
        assert_eq!(updated["connection"]["conn_id"], conn_id);
        assert_eq!(updated["connection"]["has_secret"], true);
        assert!(serde_json::to_string(&updated).unwrap().find(secret_val).is_none());

        // 6. ACL rule CRUD through the owner API.
        let (s, rule) = http_json(
            "POST",
            &format!("{base}/api/mcp-gateway/acl"),
            Some(json!({
                "conn_id": conn_id,
                "project_id": "peers-bridge",
                "scope_id": "*",
                "allow_tools": ["*"],
                "deny_tools": ["read_secret_key"],
            })),
            None,
        );
        assert_eq!(s, 201, "{rule:?}");
        let rule_id = rule["rule"]["rule_id"].as_str().unwrap().to_string();
        assert!(rule_id.starts_with("MCPA-"));
        assert_eq!(rule["rule"]["deny_tools"], json!(["read_secret_key"]));

        let (s, listed2) = http_json("GET", &format!("{base}/api/mcp-gateway/connections"), None, None);
        assert_eq!(s, 200);
        let rules = listed2["acl_rules"].as_array().unwrap();
        assert_eq!(rules.len(), 1);
        assert_eq!(rules[0]["rule_id"], rule_id);

        // Unknown conn_id rule -> 400; unknown rule delete -> 404.
        let (s, _) = http_json(
            "POST",
            &format!("{base}/api/mcp-gateway/acl"),
            Some(json!({"conn_id": "MCPC-404"})),
            None,
        );
        assert_eq!(s, 400);
        let (s, _) = http_json("DELETE", &format!("{base}/api/mcp-gateway/acl/MCPA-404"), None, None);
        assert_eq!(s, 404);

        // 7. Deleting the connection cascades its ACL rules away.
        let (s, deleted_rule) = http_json(
            "DELETE",
            &format!("{base}/api/mcp-gateway/acl/{rule_id}"),
            None,
            None,
        );
        assert_eq!(s, 200, "{deleted_rule:?}");
        assert_eq!(deleted_rule["deleted"], true);
        assert_eq!(deleted_rule["rule_id"], rule_id);

        let (s, deleted) = http_json(
            "DELETE",
            &format!("{base}/api/mcp-gateway/connections/{conn_id}"),
            None,
            None,
        );
        assert_eq!(s, 200, "{deleted:?}");
        assert_eq!(deleted["deleted"], true);
        assert_eq!(deleted["conn_id"], conn_id);
        let (s, empty) = http_json("GET", &format!("{base}/api/mcp-gateway/connections"), None, None);
        assert_eq!(s, 200);
        assert_eq!(empty["connections"].as_array().unwrap().len(), 0);
        assert_eq!(empty["acl_rules"].as_array().unwrap().len(), 0);
        let (s, _) = http_json(
            "DELETE",
            &format!("{base}/api/mcp-gateway/connections/{conn_id}"),
            None,
            None,
        );
        assert_eq!(s, 404);

        handle.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mcp_gateway_call_tool_acl_and_proposal_e2e() {
        let (handle, dir) = start_test_server(true);
        let base = format!("http://{}", handle.addr());

        // A connection whose upstream is a dead local port: if the gateway ever
        // (incorrectly) forwarded the destructive call, ureq would return a
        // connection-refused error instead of a proposal card.
        let (s, created) = http_json(
            "POST",
            &format!("{base}/api/mcp-gateway/connections"),
            Some(json!({
                "name": "dead-upstream",
                "endpoint_url": "http://127.0.0.1:1/mcp",
            })),
            None,
        );
        assert_eq!(s, 201, "{created:?}");
        let conn_id = created["connection"]["conn_id"].as_str().unwrap().to_string();

        // Allow "*" for the seeded project.
        let (s, rule) = http_json(
            "POST",
            &format!("{base}/api/mcp-gateway/acl"),
            Some(json!({
                "conn_id": conn_id,
                "project_id": "peers-bridge",
                "scope_id": "*",
                "allow_tools": ["*"],
                "deny_tools": ["read_secret_key"],
            })),
            None,
        );
        assert_eq!(s, 201, "{rule:?}");

        // Issue an MCP device token for JSON-RPC calls.
        let (s, _, issued) = http_json_with_headers(
            "POST",
            &format!("{base}/api/devices/mcp-token"),
            Some(json!({"display_name": "GatewayAgent", "teamd_url": base})),
            &[],
        );
        assert_eq!(s, 201, "{issued:?}");
        let auth_hdr = format!("Bearer {}", issued["token"].as_str().unwrap());

        let call_mcp = |id: i64, name: &str, arguments: Value| {
            http_json_with_headers(
                "POST",
                &format!("{base}/mcp"),
                Some(json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "method": "tools/call",
                    "params": {"name": name, "arguments": arguments}
                })),
                &[("Authorization", &auth_hdr)],
            )
        };

        // 1. gateway_list_connections: enabled connections + ACL summary,
        //    zero secret material.
        let (s, _, listing) = call_mcp(1, "gateway_list_connections", json!({}));
        assert_eq!(s, 200, "{listing:?}");
        let content = &listing["result"]["structuredContent"];
        let conns = content["connections"].as_array().unwrap();
        assert_eq!(conns.len(), 1);
        assert_eq!(conns[0]["name"], "dead-upstream");
        assert_eq!(conns[0]["has_secret"], false);
        assert_eq!(content["policy"]["default"], "deny");
        assert!(content["policy"]["require_approval_patterns"]
            .as_array()
            .unwrap()
            .contains(&json!("delete_")));
        assert!(serde_json::to_string(content).unwrap().find("ciphertext").is_none());
        assert!(serde_json::to_string(content).unwrap().find("nonce").is_none());

        // 2. Deny: denied tool -> tool error carrying the denial reason.
        let (s, _, denied) = call_mcp(
            2,
            "gateway_call_tool",
            json!({
                "connection": conn_id,
                "tool_name": "read_secret_key",
                "project_id": "peers-bridge",
            }),
        );
        assert_eq!(s, 200, "{denied:?}");
        assert_eq!(denied["result"]["isError"], true);
        let deny_text = denied["result"]["content"][0]["text"].as_str().unwrap();
        assert!(deny_text.contains("denied"), "{deny_text}");

        // 3. RequireApproval: destructive one-way tool never hits the dead
        //    upstream; a proposal card is created instead.
        let (s, _, proposal) = call_mcp(
            3,
            "gateway_call_tool",
            json!({
                "connection": conn_id,
                "tool_name": "delete_stale_cache",
                "arguments": {"path": "/tmp/stale"},
                "project_id": "peers-bridge",
            }),
        );
        assert_eq!(s, 200, "{proposal:?}");
        assert_eq!(proposal["result"]["isError"], false);
        let content = &proposal["result"]["structuredContent"];
        assert_eq!(content["status"], "proposal_required");
        let iid = content["interaction_id"].as_str().unwrap().to_string();
        let tid = content["thread_id"].as_str().unwrap().to_string();
        assert!(iid.starts_with("int-"), "{iid}");
        assert!(tid.starts_with("THR-"), "{tid}");
        assert!(content["reason"].as_str().unwrap().contains("destructive"));

        // The auto-created thread is needs_human and carries the approval_gate card.
        let (s, detail) = http_json("GET", &format!("{base}/api/threads/{tid}"), None, None);
        assert_eq!(s, 200, "{detail:?}");
        assert_eq!(detail["thread"]["status"], "needs_human");
        assert_eq!(detail["thread"]["kind"], "decision");
        let interactions = detail["interactions"].as_array().unwrap();
        let card = interactions
            .iter()
            .find(|i| i["interaction_id"].as_str().unwrap() == iid)
            .expect("approval_gate interaction must exist on the thread");
        assert_eq!(card["kind"], "approval_gate");
        assert_eq!(card["status"], "open");
        assert_eq!(
            card["payload"]["approval"]["tool_name"],
            "delete_stale_cache"
        );
        assert_eq!(
            card["payload"]["approval"]["connection"],
            conn_id
        );
        assert_eq!(
            card["questions"][0]["options"][0]["value"],
            "approve"
        );

        // 4. Allowed non-destructive tool -> the forward path runs and
        //    surfaces a clean upstream error (dead port, 15s timeout guard).
        let (s, _, forwarded) = call_mcp(
            4,
            "gateway_call_tool",
            json!({
                "connection": conn_id,
                "tool_name": "list_files",
                "project_id": "peers-bridge",
            }),
        );
        assert_eq!(s, 200, "{forwarded:?}");
        assert_eq!(forwarded["result"]["isError"], true);
        let fwd_text = forwarded["result"]["content"][0]["text"].as_str().unwrap();
        assert!(fwd_text.contains("upstream"), "{fwd_text}");

        // 5. Unknown connection -> clean tool error.
        let (s, _, unknown) = call_mcp(
            5,
            "gateway_call_tool",
            json!({"connection": "no-such-connection", "tool_name": "x"}),
        );
        assert_eq!(s, 200, "{unknown:?}");
        assert_eq!(unknown["result"]["isError"], true);
        assert!(unknown["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("Unknown MCP gateway connection"));

        // 6. Default-deny: a scope with no covering rule is denied.
        let (s, _, no_rule) = call_mcp(
            6,
            "gateway_call_tool",
            json!({
                "connection": conn_id,
                "tool_name": "list_files",
                "project_id": "other-project",
            }),
        );
        assert_eq!(s, 200, "{no_rule:?}");
        assert_eq!(no_rule["result"]["isError"], true);
        let text = no_rule["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("default deny") || text.contains("denied"), "{text}");

        handle.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    // UXI-R01/R02 E2E: enriched task fields, typed worklog comments and the
    // unified task timeline endpoint.
    #[test]
    fn uxi_task_enrichment_worklog_and_timeline_e2e() {
        let (handle, dir) = start_test_server(true);
        let base = format!("http://{}", handle.addr());

        // 1. Seeded task detail carries the enriched UXI fields.
        let (s, t01) = http_json("GET", &format!("{base}/api/tasks/T-01"), None, None);
        assert_eq!(s, 200, "{t01:?}");
        assert!(t01["description"].as_str().unwrap_or("").contains("v0.2"));
        assert_eq!(t01["spec_path"], "docs/specs/v0.2-pipeline.md");
        assert!(
            t01["spec_url"]
                .as_str()
                .unwrap_or("")
                .contains("v0.2-pipeline.md")
        );
        assert_eq!(t01["issue_number"], 101);
        assert!(t01["issue_url"].as_str().unwrap_or("").contains("issues/101"));
        let acs = t01["acceptance_criteria"].as_array().cloned().unwrap_or_default();
        assert_eq!(acs.len(), 3);
        assert!(acs.iter().all(|a| a.get("id").is_some() && a.get("text").is_some()));
        assert_eq!(t01["checklist_done"], 3);
        assert_eq!(t01["checklist_total"], 3);
        assert!(t01["comment_count"].as_i64().unwrap_or(0) >= 2);

        // 2. POST /api/tasks accepts the enriched fields end-to-end.
        let (s, created) = http_json(
            "POST",
            &format!("{base}/api/tasks"),
            Some(json!({
                "task_id": "T-E2E-UXI",
                "title": "E2E 보강 과제",
                "area_id": "docs",
                "description": "E2E 등록 과제 설명입니다",
                "spec_path": "docs/specs/e2e-uxi.md",
                "spec_url": "https://example.com/specs/e2e-uxi.md",
                "issue_number": 300,
                "issue_url": "https://example.com/issues/300",
                "acceptance_criteria": [
                    {"id": "ac-1", "text": "조건 1", "done": false},
                    {"id": "ac-2", "text": "조건 2", "done": true},
                ],
            })),
            None,
        );
        assert_eq!(s, 201, "{created:?}");
        assert_eq!(created["description"], "E2E 등록 과제 설명입니다");
        assert_eq!(created["spec_path"], "docs/specs/e2e-uxi.md");
        assert_eq!(created["issue_number"], 300);
        assert_eq!(created["checklist_done"], 1);
        assert_eq!(created["checklist_total"], 2);

        // 3. PATCH updates the enriched fields and appends an audit row.
        let (s, patched) = http_json(
            "PATCH",
            &format!("{base}/api/tasks/T-E2E-UXI"),
            Some(json!({
                "description": "E2E 수정된 설명입니다",
                "issue_number": 301,
                "acceptance_criteria": [
                    {"id": "ac-1", "text": "수정된 조건", "done": true},
                ],
                "actor": "e2e-tester",
            })),
            None,
        );
        assert_eq!(s, 200, "{patched:?}");
        assert_eq!(patched["description"], "E2E 수정된 설명입니다");
        assert_eq!(patched["issue_number"], 301);
        assert_eq!(patched["checklist_done"], 1);
        assert_eq!(patched["checklist_total"], 1);
        let (s, audit) = http_json(
            "GET",
            &format!("{base}/api/tasks/T-E2E-UXI/audit"),
            None,
            None,
        );
        assert_eq!(s, 200, "{audit:?}");
        let events: Vec<&str> = audit["audit"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|a| a["event"].as_str())
            .collect();
        assert!(
            events.contains(&"created") && events.contains(&"updated"),
            "audit must record created+updated: {events:?}"
        );

        // 4. GET /api/wbs passes the enriched fields through.
        let (s, wbs) = http_json(
            "GET",
            &format!("{base}/api/wbs?project_id=peers-bridge"),
            None,
            None,
        );
        assert_eq!(s, 200, "{wbs:?}");
        fn flatten_wbs_tasks(nodes: &[Value], out: &mut Vec<Value>) {
            for n in nodes {
                out.push(n.clone());
                if let Some(children) = n["children"].as_array() {
                    flatten_wbs_tasks(children, out);
                }
            }
        }
        let mut wbs_tasks: Vec<Value> = Vec::new();
        for ms in wbs["milestones"].as_array().unwrap() {
            if let Some(ms_tasks) = ms["tasks"].as_array() {
                flatten_wbs_tasks(ms_tasks, &mut wbs_tasks);
            }
        }
        flatten_wbs_tasks(
            wbs["unscheduled_tasks"].as_array().unwrap(),
            &mut wbs_tasks,
        );
        let e2e_task = wbs_tasks
            .iter()
            .find(|t| t["task_id"].as_str() == Some("T-E2E-UXI"))
            .expect("T-E2E-UXI must appear in WBS");
        assert_eq!(e2e_task["description"], "E2E 수정된 설명입니다");
        assert_eq!(e2e_task["checklist_total"], 1);

        // 5. POST /api/tasks/<id>/comments with entry_kind=worklog (and ok marker).
        let (s, worklog) = http_json(
            "POST",
            &format!("{base}/api/tasks/T-E2E-UXI/comments"),
            Some(json!({
                "author": "e2e-tester",
                "body": "E2E 작업 로그 기록",
                "entry_kind": "worklog",
            })),
            None,
        );
        assert_eq!(s, 201, "{worklog:?}");
        assert_eq!(worklog["entry_kind"], "worklog");
        assert_eq!(worklog["ok"], true);

        // Invalid entry_kind is rejected with 400 (body still required).
        let (s, bad_kind) = http_json(
            "POST",
            &format!("{base}/api/tasks/T-E2E-UXI/comments"),
            Some(json!({"body": "x", "entry_kind": "chat"})),
            None,
        );
        assert_eq!(s, 400, "{bad_kind:?}");
        assert!(bad_kind["error"].as_str().unwrap_or("").contains("entry_kind"));

        // 6. GET /api/tasks/<id>/timeline merges comments + audit chronologically.
        let (s, timeline) = http_json(
            "GET",
            &format!("{base}/api/tasks/T-E2E-UXI/timeline"),
            None,
            None,
        );
        assert_eq!(s, 200, "{timeline:?}");
        assert_eq!(timeline["task_id"], "T-E2E-UXI");
        let entries = timeline["entries"].as_array().cloned().unwrap_or_default();
        assert!(entries.len() >= 3, "timeline needs audit+comment entries: {entries:?}");
        let types: Vec<&str> = entries.iter().filter_map(|e| e["type"].as_str()).collect();
        assert!(types.contains(&"worklog"), "timeline must include worklog: {types:?}");
        assert!(types.contains(&"audit"), "timeline must include audit: {types:?}");
        let ats: Vec<i64> = entries.iter().filter_map(|e| e["at"].as_i64()).collect();
        let mut sorted = ats.clone();
        sorted.sort_unstable();
        assert_eq!(ats, sorted, "timeline entries must be chronological");

        // Timeline on seeded task includes typed seeded comments too.
        let (s, tl_t01) = http_json("GET", &format!("{base}/api/tasks/T-01/timeline"), None, None);
        assert_eq!(s, 200, "{tl_t01:?}");
        let t01_types: Vec<&str> = tl_t01["entries"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|e| e["type"].as_str())
            .collect();
        assert!(t01_types.contains(&"worklog"), "{t01_types:?}");
        assert!(t01_types.contains(&"decision"), "{t01_types:?}");
        assert!(t01_types.contains(&"audit"), "{t01_types:?}");

        // Unknown task -> 404.
        let (s, missing) = http_json(
            "GET",
            &format!("{base}/api/tasks/T-404/timeline"),
            None,
            None,
        );
        assert_eq!(s, 404, "{missing:?}");

        handle.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    // UXI-R01/R02 E2E: area commits endpoint, enriched action-first inflight
    // board, project-scoped devices/participants, and member roster CRUD.
    #[test]
    fn uxi_area_commits_inflight_devices_members_e2e() {
        let (handle, dir) = start_test_server(true);
        let base = format!("http://{}", handle.addr());

        // 1. GET /api/areas/<id>/commits returns persisted commits for the area.
        let (s, web_commits) = http_json(
            "GET",
            &format!("{base}/api/areas/web/commits"),
            None,
            None,
        );
        assert_eq!(s, 200, "{web_commits:?}");
        assert_eq!(web_commits["area_id"], "web");
        assert_eq!(web_commits["branch"], "area/web");
        let commits = web_commits["commits"].as_array().cloned().unwrap_or_default();
        assert!(!commits.is_empty(), "seeded web area must have commits");
        assert_eq!(commits[0]["short_sha"].as_str().map(str::len), Some(7));
        assert!(
            commits[0]["message"].as_str().unwrap_or("").contains("DriftBadge"),
            "{commits:?}"
        );
        assert!(commits.iter().all(|c| c.get("sha").and_then(Value::as_str).is_some()));

        // Unknown area -> 404.
        let (s, missing) = http_json(
            "GET",
            &format!("{base}/api/areas/nope/commits"),
            None,
            None,
        );
        assert_eq!(s, 404, "{missing:?}");

        // 2. GET /api/areas carries the parsed git/PR context.
        let (s, areas) = http_json(
            "GET",
            &format!("{base}/api/areas?project_id=peers-bridge"),
            None,
            None,
        );
        assert_eq!(s, 200, "{areas:?}");
        let web_area = areas["areas"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["area_id"].as_str() == Some("web"))
            .unwrap()
            .clone();
        assert!(web_area["pr_summary"].as_str().unwrap_or("").contains("드리프트"));
        assert_eq!(web_area["pr_additions"], 486);
        assert_eq!(web_area["pr_deletions"], 74);
        assert_eq!(web_area["pr_changed_files"], 3);
        let web_files = web_area["pr_files"].as_array().cloned().unwrap_or_default();
        assert_eq!(web_files.len(), 3);
        assert!(
            web_files
                .iter()
                .any(|f| f["filename"].as_str() == Some("src/shared/types.ts")
                    && f["violation"] == Value::from(true)),
            "{web_files:?}"
        );
        let web_checks = web_area["ci_checks"].as_array().cloned().unwrap_or_default();
        assert!(web_checks.iter().any(|c| c["conclusion"] == "failure"));

        // 3. GET /api/inflight is action-first and enriched.
        let (s, inflight) = http_json(
            "GET",
            &format!("{base}/api/inflight?project_id=peers-bridge"),
            None,
            None,
        );
        assert_eq!(s, 200, "{inflight:?}");
        let sections = inflight["sections"].as_array().cloned().unwrap_or_default();
        assert_eq!(sections.len(), 7);
        let keys: Vec<&str> = sections.iter().filter_map(|sec| sec["key"].as_str()).collect();
        assert_eq!(
            keys,
            vec!["failing", "ready_review", "verifying", "merge_queue", "coding", "shipping", "landed"],
            "action-first section order required"
        );
        let all_items: Vec<Value> = sections
            .iter()
            .flat_map(|sec| sec["items"].as_array().cloned().unwrap_or_default())
            .collect();
        let web_item = all_items
            .iter()
            .find(|it| it["area_id"].as_str() == Some("web"))
            .cloned()
            .expect("inflight must include the web area item");
        assert!(web_item["pr_summary"].as_str().unwrap_or("").contains("드리프트"));
        let inflight_files = web_item["pr_files"].as_array().cloned().unwrap_or_default();
        assert!(inflight_files
            .iter()
            .any(|f| f["violation"] == Value::from(true)));
        let inflight_checks = web_item["ci_checks"].as_array().cloned().unwrap_or_default();
        assert!(inflight_checks.iter().any(|c| c["conclusion"] == "failure"));
        assert!(
            web_item["recent_commits"]
                .as_array()
                .map(|c| !c.is_empty())
                .unwrap_or(false)
        );
        assert!(web_item["task_description"].as_str().unwrap_or("").len() > 0);

        // 4. GET /api/devices supports ?project_id= scoping with participants.
        let (s, devices_all) = http_json("GET", &format!("{base}/api/devices"), None, None);
        assert_eq!(s, 200, "{devices_all:?}");
        assert!(devices_all["project_id"].is_null());
        for dev in devices_all["devices"].as_array().unwrap() {
            assert!(dev.get("in_project").and_then(Value::as_bool).is_some());
            assert!(dev.get("project_ids").and_then(Value::as_array).is_some());
        }
        assert!(!devices_all["project_participants"].as_array().unwrap().is_empty());

        let (s, devices_scoped) = http_json(
            "GET",
            &format!("{base}/api/devices?project_id=peers-bridge"),
            None,
            None,
        );
        assert_eq!(s, 200, "{devices_scoped:?}");
        assert_eq!(devices_scoped["project_id"], "peers-bridge");
        let mac_dev = devices_scoped["devices"]
            .as_array()
            .unwrap()
            .iter()
            .find(|d| d["host_id"].as_str() == Some("mac"))
            .unwrap()
            .clone();
        assert_eq!(mac_dev["in_project"], true);
        assert_eq!(mac_dev["project_ids"], json!(["peers-bridge"]));
        let participants = devices_scoped["project_participants"].as_array().cloned().unwrap_or_default();
        assert!(participants.len() >= 4, "4+ seeded participants: {participants:?}");
        let mac_coder = participants
            .iter()
            .find(|p| p["peer_id"].as_str() == Some("mac-coder"))
            .cloned()
            .expect("mac-coder must be a participant");
        assert_eq!(mac_coder["source"], "explicit");
        assert_eq!(mac_coder["project_role"], "리드");
        let owned: Vec<&str> = mac_coder["owned_areas"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|a| a["area_id"].as_str())
            .collect();
        assert!(owned.contains(&"docs"), "mac-coder owns docs: {owned:?}");
        assert!(mac_coder.get("active_tasks").and_then(Value::as_array).is_some());
        assert_eq!(mac_coder["project_ids"], json!(["peers-bridge"]));

        // 5. GET /api/projects/<id>/members returns the seeded roster.
        let (s, members) = http_json(
            "GET",
            &format!("{base}/api/projects/peers-bridge/members"),
            None,
            None,
        );
        assert_eq!(s, 200, "{members:?}");
        assert_eq!(members["project_id"], "peers-bridge");
        assert_eq!(members["members"].as_array().unwrap().len(), 4);

        let (s, missing_proj) = http_json(
            "GET",
            &format!("{base}/api/projects/PRJ-404/members"),
            None,
            None,
        );
        assert_eq!(s, 404, "{missing_proj:?}");

        // 6. POST /api/projects/<id>/members upserts; DELETE removes.
        let (s, removed) = http_json(
            "DELETE",
            &format!("{base}/api/projects/peers-bridge/members/win-coder"),
            None,
            None,
        );
        assert_eq!(s, 200, "{removed:?}");
        assert_eq!(removed["ok"], true);

        let (s, roster_after_del) = http_json(
            "GET",
            &format!("{base}/api/projects/peers-bridge/members"),
            None,
            None,
        );
        assert_eq!(s, 200, "{roster_after_del:?}");
        assert_eq!(roster_after_del["members"].as_array().unwrap().len(), 3);

        // Create path -> 201 (win-coder is no longer an explicit member).
        let (s, created_member) = http_json(
            "POST",
            &format!("{base}/api/projects/peers-bridge/members"),
            Some(json!({
                "peer_id": "win-coder",
                "project_role": "프론트엔드",
                "owned_area_ids": ["web"],
                "notes": "E2E 재배정",
            })),
            None,
        );
        assert_eq!(s, 201, "{created_member:?}");
        assert_eq!(created_member["project_role"], "프론트엔드");
        assert_eq!(created_member["owned_area_ids"], json!(["web"]));

        // Update path -> 200.
        let (s, updated_member) = http_json(
            "POST",
            &format!("{base}/api/projects/peers-bridge/members"),
            Some(json!({
                "peer_id": "win-coder",
                "project_role": "프론트엔드 리드",
                "owned_area_ids": ["web"],
                "notes": "E2E 역할 승격",
            })),
            None,
        );
        assert_eq!(s, 200, "{updated_member:?}");
        assert_eq!(updated_member["project_role"], "프론트엔드 리드");

        // Validation: unknown peer -> 404; unknown project -> 404;
        // missing peer_id -> 400; area outside project -> 400.
        let (s, unknown_peer) = http_json(
            "POST",
            &format!("{base}/api/projects/peers-bridge/members"),
            Some(json!({"peer_id": "ghost-peer"})),
            None,
        );
        assert_eq!(s, 404, "{unknown_peer:?}");
        let (s, unknown_project) = http_json(
            "POST",
            &format!("{base}/api/projects/PRJ-404/members"),
            Some(json!({"peer_id": "win-coder"})),
            None,
        );
        assert_eq!(s, 404, "{unknown_project:?}");
        let (s, no_peer) = http_json(
            "POST",
            &format!("{base}/api/projects/peers-bridge/members"),
            Some(json!({"project_role": "x"})),
            None,
        );
        assert_eq!(s, 400, "{no_peer:?}");
        let (s, bad_area) = http_json(
            "POST",
            &format!("{base}/api/projects/peers-bridge/members"),
            Some(json!({
                "peer_id": "win-coder",
                "owned_area_ids": ["no-such-area"],
            })),
            None,
        );
        assert_eq!(s, 400, "{bad_area:?}");

        // DELETE 404 for an unknown peer.
        let (s, del_missing) = http_json(
            "DELETE",
            &format!("{base}/api/projects/peers-bridge/members/ghost-peer"),
            None,
            None,
        );
        assert_eq!(s, 404, "{del_missing:?}");

        // 7. Removing the explicit row keeps win-coder as an *inferred*
        // participant (he owns the web area host + T-06 assignment).
        let (s, removed_again) = http_json(
            "DELETE",
            &format!("{base}/api/projects/peers-bridge/members/win-coder"),
            None,
            None,
        );
        assert_eq!(s, 200, "{removed_again:?}");
        let (s, participants_final) = http_json(
            "GET",
            &format!("{base}/api/devices?project_id=peers-bridge"),
            None,
            None,
        );
        assert_eq!(s, 200, "{participants_final:?}");
        let win_part = participants_final["project_participants"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["peer_id"].as_str() == Some("win-coder"))
            .cloned()
            .expect("win-coder must remain an inferred participant");
        assert_eq!(win_part["source"], "inferred");
        assert_eq!(win_part["project_ids"], json!(["peers-bridge"]));

        handle.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn hdb_patch_routes_and_mcp_21_tools_e2e() {
        let (handle, dir) = start_test_server(true);
        let base = format!("http://{}", handle.addr());

        // HTTP PATCH routes expose the human-readable decision brief and area description.
        let (s, created_thread) = http_json(
            "POST",
            &format!("{base}/api/threads"),
            Some(json!({
                "project_id": "peers-bridge",
                "area_id": "api",
                "kind": "decision",
                "status": "needs_human",
                "title": "HTTP 결정 브리프",
                "decision_question": "외부 승인을 기다릴까요?",
                "context_summary": "벤더 승인 전에도 내부 인터페이스는 확정할 수 있습니다.",
                "options": [
                    {"id": "wait", "label": "승인 대기", "recommended": false},
                    {"id": "start", "label": "내부 구현 선행", "recommended": true}
                ],
                "waiting_on": "human"
            })),
            None,
        );
        assert_eq!(s, 201, "{created_thread:?}");
        let thread_id = created_thread["thread_id"].as_str().unwrap().to_string();

        let (s, patched_thread) = http_json(
            "PATCH",
            &format!("{base}/api/threads/{thread_id}"),
            Some(json!({
                "waiting_on": "external",
                "waiting_reason": "벤더 승인 회신 대기",
                "recommendation": "내부 구현 선행"
            })),
            None,
        );
        assert_eq!(s, 200, "{patched_thread:?}");
        assert_eq!(patched_thread["waiting_on"], "external");
        assert_eq!(patched_thread["waiting_reason"], "벤더 승인 회신 대기");
        assert_eq!(patched_thread["status"], "open");

        let (s, patched_area) = http_json(
            "PATCH",
            &format!("{base}/api/areas/api"),
            Some(json!({"description": "HTTP로 갱신한 API 영역 설명"})),
            None,
        );
        assert_eq!(s, 200, "{patched_area:?}");
        assert_eq!(patched_area["description"], "HTTP로 갱신한 API 영역 설명");

        let (s, resolved) = http_json(
            "POST",
            &format!("{base}/api/threads/{thread_id}/resolve"),
            Some(json!({
                "resolution": "내부 인터페이스를 먼저 확정합니다.",
                "decided_by": "human",
                "selected_option_label": "내부 구현 선행"
            })),
            None,
        );
        assert_eq!(s, 200, "{resolved:?}");
        assert_eq!(resolved["thread"]["status"], "resolved");
        assert_eq!(resolved["thread"]["waiting_on"], "none");
        assert!(resolved["thread"]["resolution"]
            .as_str()
            .unwrap()
            .contains("내부 구현 선행"));

        // MCP machine token for JSON-RPC calls.
        let (s, _, issued) = http_json_with_headers(
            "POST",
            &format!("{base}/api/devices/mcp-token"),
            Some(json!({"display_name": "HdbMcpAgent", "teamd_url": base})),
            &[],
        );
        assert_eq!(s, 201, "{issued:?}");
        let auth_hdr = format!("Bearer {}", issued["token"].as_str().unwrap());
        let call_mcp_url = |url: String, id: i64, name: &str, arguments: Value| {
            http_json_with_headers(
                "POST",
                &url,
                Some(json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "method": "tools/call",
                    "params": {"name": name, "arguments": arguments}
                })),
                &[("Authorization", &auth_hdr)],
            )
        };
        let call_mcp = |id: i64, name: &str, arguments: Value| {
            call_mcp_url(format!("{base}/mcp"), id, name, arguments)
        };

        let (s, _, list_resp) = http_json_with_headers(
            "POST",
            &format!("{base}/mcp"),
            Some(json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {}})),
            &[("Authorization", &auth_hdr)],
        );
        assert_eq!(s, 200, "{list_resp:?}");
        assert_eq!(crate::mcp::MCP_TOOL_NAMES.len(), 21);
        let tools = list_resp["result"]["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 21);
        let names: Vec<&str> = tools.iter().filter_map(|t| t["name"].as_str()).collect();
        assert!(names.contains(&"update_decision"), "{names:?}");
        assert!(names.contains(&"update_area"), "{names:?}");

        let compact_url = format!("{base}/mcp?compact_tools=1");
        let (s, _, compact_list) = http_json_with_headers(
            "POST",
            &compact_url,
            Some(json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}})),
            &[("Authorization", &auth_hdr)],
        );
        assert_eq!(s, 200, "{compact_list:?}");
        let compact_names: Vec<&str> = compact_list["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        assert_eq!(compact_names, vec!["team_search_tools", "team_call_tool"]);

        let (s, _, search) = call_mcp_url(
            compact_url.clone(),
            3,
            "team_search_tools",
            json!({"query": "update", "include_schemas": true}),
        );
        assert_eq!(s, 200, "{search:?}");
        let found = search["result"]["structuredContent"]["tools"]
            .as_array()
            .unwrap();
        let found_names: Vec<&str> = found.iter().filter_map(|t| t["name"].as_str()).collect();
        assert_eq!(search["result"]["structuredContent"]["total_tools"], 21);
        assert!(found_names.contains(&"update_decision"), "{found_names:?}");
        assert!(found_names.contains(&"update_area"), "{found_names:?}");
        assert!(found_names.contains(&"update_project"), "{found_names:?}");
        assert!(found
            .iter()
            .any(|t| t["name"] == "update_decision" && t["inputSchema"]["properties"]["waiting_on"].is_object()));
        assert!(found
            .iter()
            .any(|t| t["name"] == "update_area" && t["inputSchema"]["properties"]["description"].is_object()));

        // Thin registrations return human-readable quality warnings.
        let (s, _, thin_decision) = call_mcp(
            4,
            "open_decision",
            json!({"title": "얇은 결정", "body": "브리프 없이 열린 결정"}),
        );
        assert_eq!(s, 200, "{thin_decision:?}");
        assert_eq!(thin_decision["result"]["isError"], false, "{thin_decision:?}");
        let thin_thread = &thin_decision["result"]["structuredContent"];
        assert!(thin_thread["data_quality_warnings"]
            .as_array()
            .map(|w| !w.is_empty())
            .unwrap_or(false), "{thin_thread:?}");
        let thin_thread_id = thin_thread["thread_id"].as_str().unwrap().to_string();

        let (s, _, thin_task) = call_mcp(
            5,
            "create_task",
            json!({"title": "얇은 작업", "area_id": "docs"}),
        );
        assert_eq!(s, 200, "{thin_task:?}");
        assert_eq!(thin_task["result"]["isError"], false, "{thin_task:?}");
        assert!(thin_task["result"]["structuredContent"]["data_quality_warnings"]
            .as_array()
            .map(|w| !w.is_empty())
            .unwrap_or(false), "{thin_task:?}");

        // The two new MCP tools update the same core records end-to-end.
        let (s, _, updated_decision) = call_mcp(
            6,
            "update_decision",
            json!({
                "thread_id": thin_thread_id,
                "decision_question": "외부 응답을 기다리는 동안 무엇을 해야 합니까?",
                "context_summary": "벤더 회신 전까지 인터페이스 초안을 정리합니다.",
                "options": [
                    {"id": "wait", "label": "회신 대기"},
                    {"id": "draft", "label": "초안 정리", "recommended": true}
                ]
            }),
        );
        assert_eq!(s, 200, "{updated_decision:?}");
        assert_eq!(updated_decision["result"]["isError"], false, "{updated_decision:?}");
        let updated_thread = &updated_decision["result"]["structuredContent"];
        assert_eq!(
            updated_thread["decision_question"],
            "외부 응답을 기다리는 동안 무엇을 해야 합니까?"
        );
        assert_eq!(updated_thread["options"].as_array().unwrap().len(), 2);

        let (s, _, updated_area) = call_mcp(
            7,
            "update_area",
            json!({"area_id": "docs", "description": "MCP로 갱신한 문서 영역 설명"}),
        );
        assert_eq!(s, 200, "{updated_area:?}");
        assert_eq!(updated_area["result"]["isError"], false, "{updated_area:?}");
        assert_eq!(
            updated_area["result"]["structuredContent"]["description"],
            "MCP로 갱신한 문서 영역 설명"
        );

        handle.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mcp_update_project_structured_summary_security_and_human_e2e() {
        let (handle, dir) = start_test_server(true);
        let base = format!("http://{}", handle.addr());

        let (s, _, issued) = http_json_with_headers(
            "POST",
            &format!("{base}/api/devices/mcp-token"),
            Some(json!({"display_name": "ProjectAgent", "teamd_url": base})),
            &[],
        );
        assert_eq!(s, 201, "{issued:?}");
        let machine_auth = format!("Bearer {}", issued["token"].as_str().unwrap());
        let call_mcp_with_auth = |id: i64, name: &str, arguments: Value, auth_hdr: &str| {
            http_json_with_headers(
                "POST",
                &format!("{base}/mcp"),
                Some(json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "method": "tools/call",
                    "params": {"name": name, "arguments": arguments}
                })),
                &[("Authorization", auth_hdr)],
            )
        };
        let call_machine = |id: i64, name: &str, arguments: Value| {
            call_mcp_with_auth(id, name, arguments, &machine_auth)
        };

        // Machine tokens can fill the canonical structured project summary.
        let (s, _, created) = call_machine(
            1,
            "update_project",
            json!({
                "project_id": "peers-bridge",
                "overview": "분산 AI 팀의 프로젝트 카드",
                "work": "포트폴리오 카드 자동화",
                "submission_id": "PF-2026-001",
                "deploy_url": "https://portfolio.example.com"
            }),
        );
        assert_eq!(s, 200, "{created:?}");
        assert_eq!(created["result"]["isError"], false, "{created:?}");
        let project = &created["result"]["structuredContent"];
        let canonical = "[개요] 분산 AI 팀의 프로젝트 카드\n[작품] 포트폴리오 카드 자동화\n[신청 ID] PF-2026-001";
        assert_eq!(project["description"], canonical);
        assert_eq!(project["deploy_url"], "https://portfolio.example.com");
        assert_eq!(project["data_quality_warnings"], json!([]));

        // A direct description update can seed non-canonical preserved tags.
        let with_account = format!("{canonical}\n[계정] portfolio-bot");
        let (s, _, direct) = call_machine(
            2,
            "update_project",
            json!({"project_id": "peers-bridge", "description": with_account}),
        );
        assert_eq!(s, 200, "{direct:?}");
        assert_eq!(direct["result"]["isError"], false, "{direct:?}");
        assert_eq!(direct["result"]["structuredContent"]["description"], with_account);

        // Partial structured updates merge into the existing description and
        // preserve known extra tags such as [계정].
        let (s, _, partial) = call_machine(
            3,
            "update_project",
            json!({"project_id": "peers-bridge", "work": "갱신된 포트폴리오 작품"}),
        );
        assert_eq!(s, 200, "{partial:?}");
        assert_eq!(partial["result"]["isError"], false, "{partial:?}");
        assert_eq!(
            partial["result"]["structuredContent"]["description"],
            "[개요] 분산 AI 팀의 프로젝트 카드\n[작품] 갱신된 포트폴리오 작품\n[신청 ID] PF-2026-001\n[계정] portfolio-bot"
        );

        // Omitting required canonical tags produces explicit quality warnings.
        let (s, _, missing) = call_machine(
            4,
            "update_project",
            json!({"project_id": "peers-bridge", "work": "", "submission_id": ""}),
        );
        assert_eq!(s, 200, "{missing:?}");
        assert_eq!(missing["result"]["isError"], false, "{missing:?}");
        let warnings = missing["result"]["structuredContent"]["data_quality_warnings"]
            .as_array()
            .unwrap();
        assert!(warnings.len() >= 2, "{warnings:?}");
        let warning_text = warnings
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(warning_text.contains("[작품]"), "{warning_text}");
        assert!(warning_text.contains("[신청 ID]"), "{warning_text}");

        // Machine device tokens cannot mutate administrative project settings.
        for (id, field, value) in [
            (10, "status", "archived"),
            (11, "repo", "evil/repo"),
            (12, "name", "machine-renamed"),
        ] {
            let (s, _, rejected) = call_machine(
                id,
                "update_project",
                json!({"project_id": "peers-bridge", field: value}),
            );
            assert_eq!(s, 200, "{rejected:?}");
            assert_eq!(rejected["result"]["isError"], true, "{rejected:?}");
            let err = rejected["result"]["content"][0]["text"].as_str().unwrap_or("");
            assert!(err.contains("administrative project settings require a human owner"), "{err}");
        }

        // Non-http(s) deploy URLs are rejected at the MCP boundary.
        for (id, raw_url) in [
            (13, "javascript:alert(1)"),
            (14, "https://example.com/with space"),
            (15, " https://example.com"),
        ] {
            let (s, _, bad_url) = call_machine(
                id,
                "update_project",
                json!({"project_id": "peers-bridge", "deploy_url": raw_url}),
            );
            assert_eq!(s, 200, "{bad_url:?}");
            assert_eq!(bad_url["result"]["isError"], true, "{bad_url:?}");
            assert!(bad_url["result"]["content"][0]["text"]
                .as_str()
                .unwrap_or("")
                .contains("deploy_url"));
        }

        // A human owner token can update administrative fields and structured
        // summary fields in the same call.
        let local_token = read_local_token(&dir);
        let human_auth = format!("Bearer {local_token}");
        let (s, _, human) = call_mcp_with_auth(
            16,
            "update_project",
            json!({
                "project_id": "peers-bridge",
                "name": "Human-approved portfolio",
                "status": "active",
                "overview": "사람이 검토한 개요",
                "work": "사람이 검토한 작품",
                "submission_id": "PF-2026-001",
                "team": "owner, portfolio-bot"
            }),
            &human_auth,
        );
        assert_eq!(s, 200, "{human:?}");
        assert_eq!(human["result"]["isError"], false, "{human:?}");
        let human_project = &human["result"]["structuredContent"];
        assert_eq!(human_project["name"], "Human-approved portfolio");
        assert_eq!(human_project["status"], "active");
        assert_eq!(
            human_project["description"],
            "[개요] 사람이 검토한 개요\n[작품] 사람이 검토한 작품\n[신청 ID] PF-2026-001\n[팀원] owner, portfolio-bot\n[계정] portfolio-bot"
        );
        assert_eq!(human_project["data_quality_warnings"], json!([]));

        for (id, field, value, expected) in [
            (20, "deploy_note", "staging\n[상태] 보관", "single line"),
            (21, "overview", "AI [작품] 테스트", "embedded [작품]"),
            (22, "deploy_note", "ok [신청 ID] SPOOF-999", "embedded [신청 ID]"),
        ] {
            let (s, _, rejected) = call_machine(
                id,
                "update_project",
                json!({"project_id": "peers-bridge", field: value}),
            );
            assert_eq!(s, 200, "{rejected:?}");
            assert_eq!(rejected["result"]["isError"], true, "{rejected:?}");
            let err = rejected["result"]["content"][0]["text"]
                .as_str()
                .unwrap_or("");
            assert!(err.contains(expected), "{err}");
        }

        let (s, _, cr_smuggled_status) = call_machine(
            29,
            "update_project",
            json!({
                "project_id": "peers-bridge",
                "description": "[개요] 정상\n[상\r태] 보관"
            }),
        );
        assert_eq!(s, 200, "{cr_smuggled_status:?}");
        assert_eq!(
            cr_smuggled_status["result"]["isError"], true,
            "{cr_smuggled_status:?}"
        );

        let (s, _, machine_status) = call_machine(
            23,
            "update_project",
            json!({
                "project_id": "peers-bridge",
                "description": "[개요] 사람이 검토한 개요\n[상태] 보관"
            }),
        );
        assert_eq!(s, 200, "{machine_status:?}");
        assert_eq!(machine_status["result"]["isError"], true, "{machine_status:?}");
        let err = machine_status["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or("");
        assert!(
            err.contains("Machine device tokens may not add, modify, or remove [상태]"),
            "{err}"
        );

        let inline_existing = "[개요] 구 개요 [계정] bot@example.com [아이디어] AI 포트폴리오 [신청 ID] SUB-77";
        let (s, _, inline_seed) = call_machine(
            24,
            "update_project",
            json!({"project_id": "peers-bridge", "description": inline_existing}),
        );
        assert_eq!(s, 200, "{inline_seed:?}");
        assert_eq!(inline_seed["result"]["isError"], false, "{inline_seed:?}");

        let (s, _, inline_partial) = call_machine(
            25,
            "update_project",
            json!({"project_id": "peers-bridge", "overview": "신 개요"}),
        );
        assert_eq!(s, 200, "{inline_partial:?}");
        assert_eq!(inline_partial["result"]["isError"], false, "{inline_partial:?}");
        let inline_updated = "[개요] 신 개요\n[신청 ID] SUB-77\n[계정] bot@example.com\n[아이디어] AI 포트폴리오";
        assert_eq!(
            inline_partial["result"]["structuredContent"]["description"],
            inline_updated
        );

        let human_status_description = format!("{inline_updated}\n[상태] 보관");
        let (s, _, human_status) = call_mcp_with_auth(
            26,
            "update_project",
            json!({
                "project_id": "peers-bridge",
                "description": human_status_description
            }),
            &human_auth,
        );
        assert_eq!(s, 200, "{human_status:?}");
        assert_eq!(human_status["result"]["isError"], false, "{human_status:?}");
        assert_eq!(
            human_status["result"]["structuredContent"]["description"],
            format!("{inline_updated}\n[상태] 보관")
        );

        for (id, description) in [
            (27, inline_updated.to_string()),
            (28, format!("{inline_updated}\n[상태] 활성")),
        ] {
            let (s, _, rejected) = call_machine(
                id,
                "update_project",
                json!({"project_id": "peers-bridge", "description": description}),
            );
            assert_eq!(s, 200, "{rejected:?}");
            assert_eq!(rejected["result"]["isError"], true, "{rejected:?}");
            let err = rejected["result"]["content"][0]["text"]
                .as_str()
                .unwrap_or("");
            assert!(
                err.contains("Machine device tokens may not add, modify, or remove [상태]"),
                "{err}"
            );
        }

        let operating_description = format!("{inline_updated}\n[상태] 운영");
        let (s, _, human_operating) = call_mcp_with_auth(
            30,
            "update_project",
            json!({
                "project_id": "peers-bridge",
                "description": operating_description
            }),
            &human_auth,
        );
        assert_eq!(s, 200, "{human_operating:?}");
        assert_eq!(human_operating["result"]["isError"], false, "{human_operating:?}");

        let (s, _, duplicated_status) = call_machine(
            31,
            "update_project",
            json!({
                "project_id": "peers-bridge",
                "description": "[개요] 정상\n[상태] 보관\n[상태] 운영"
            }),
        );
        assert_eq!(s, 200, "{duplicated_status:?}");
        assert_eq!(duplicated_status["result"]["isError"], true, "{duplicated_status:?}");

        handle.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

}
