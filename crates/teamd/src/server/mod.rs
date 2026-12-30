//! Complete pure-stdlib HTTP/1.1 + SSE server for `teamd`.
//!
//! Maintains 100% route, status-code, JSON payload, CORS, and SSE EventBus parity
//! with the Python reference server (`teamd/server.py`).

use crate::auth::{
    clear_me_session_cookie, client_rate_key_with_proxies, dpop_ath, extract_cookie,
    generate_pairing_code, generate_random_hex, hash_pairing_code, is_https_request,
    is_trusted_proxy_peer, is_well_formed_pairing_code, issue_me_session_cookie, now_unix_sec,
    parse_trusted_proxy_list, verify_dpop_proof, verify_dpop_proof_for_jkt, AuthConfig,
    DpopReplayCache, LocalAccessToken, LoginRateLimiter, TrustedProxy, CREDENTIAL_PREFIX,
    ME_SESSION_COOKIE_NAME, SESSION_COOKIE_NAME,
};
use crate::broker_client::{self, BrokerClient, BrokerError};
use crate::github_sync::{self, GitHubClient};
use crate::http_proto::{
    serve_sse_with_keepalive, EventBus, HttpParseError, HttpRequest, HttpResponse,
    DEFAULT_BODY_READ_TIMEOUT_SEC, DEFAULT_HEADER_READ_TIMEOUT_SEC, DEFAULT_SSE_KEEPALIVE_SEC,
};
use crate::installer::{self, TargetOs};
use crate::mcp;
use crate::mcp_gateway as mcp_gateway_registry;
use peers_relay::tunnel::{default_relay_key_path, HostUplinkHandle, HostUplinkStatus};
use rusqlite::{Connection, ErrorCode};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use teamd_access_invariants as inv;
use teamd_core::completion;
use teamd_core::db::{self, DbError};
use teamd_core::evidence::{self, EvidenceError};
use teamd_core::inflight;
use teamd_core::seed;
use teamd_core::state_machine::{self, LeaseWatchdog};

mod access;
mod idempotency;
mod interactions;
pub(crate) mod limits;
mod mcp_gateway;
mod people;
mod push;
mod routes_get;
mod routes_mutate;
mod routes_post;
#[cfg(test)]
mod evidence_link_tests;
#[cfg(test)]
mod people_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod ux_p0_w2_tests;

use access::*;
use idempotency::*;
use interactions::*;
use limits::*;
use mcp_gateway::*;
pub(crate) use people::{is_loopback_url, normalize_public_url};
use routes_get::*;
use routes_mutate::*;
pub(crate) use routes_post::reevaluate_pending_link_evidence;
use routes_post::*;

pub const EMBEDDED_TEAM_HTML: &str = include_str!("../../../../web/team.html");
pub const EMBEDDED_ME_HTML: &str = include_str!("../../../../web/me.html");
pub const EMBEDDED_ME_CSS: &str = include_str!("../../../../web/me.css");
pub const EMBEDDED_ME_JS: &str = include_str!("../../../../web/me.js");

/// Default maximum number of concurrent open client connections.
pub const DEFAULT_MAX_CONNECTIONS: usize = 256;

/// Default maximum number of concurrent open connections per client IP (unauthenticated).
pub const DEFAULT_MAX_CONNS_PER_IP: usize = 64;

/// Default maximum number of concurrent open authenticated connections per principal.
pub const DEFAULT_MAX_CONNS_PER_ACTOR: usize = 192;

/// Short header read timeout applied to reserve-lane connections when normal
/// header-wait slots are saturated.
const RESERVE_HEADER_READ_TIMEOUT: Duration = Duration::from_millis(250);

/// Default total socket read/write timeout after request headers have completed.
const BODY_IO_TIMEOUT: Duration = Duration::from_secs(DEFAULT_BODY_READ_TIMEOUT_SEC);

/// Brief backoff after accept errors to prevent CPU spinning.
const ACCEPT_ERR_BACKOFF: Duration = Duration::from_millis(10);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ConnRejectReason {
    GlobalLimit,
}

#[derive(Default)]
struct ConnCounts {
    total: usize,
    header_wait: usize,
    per_ip: HashMap<String, usize>,
    per_actor: HashMap<String, usize>,
}

/// Shared concurrency guard tracking total, header-reading, unauthenticated per-IP,
/// and authenticated per-principal connections.
pub(crate) struct ConnectionLimiter {
    max_connections: usize,
    max_header_wait: usize,
    max_conns_per_ip: usize,
    max_conns_per_actor: usize,
    counts: Mutex<ConnCounts>,
}

pub(crate) fn compute_max_header_wait(max_connections: usize) -> usize {
    let max_conn = max_connections.max(1);
    if max_conn <= 1 {
        return 1;
    }
    let reserve = (max_conn / 4).clamp(1, 32);
    max_conn.saturating_sub(reserve).max(1)
}

fn dec_map(map: &mut HashMap<String, usize>, key: &str) {
    if let Some(entry) = map.get_mut(key) {
        *entry = entry.saturating_sub(1);
        if *entry == 0 {
            map.remove(key);
        }
    }
}

impl ConnectionLimiter {
    pub(crate) fn new(
        max_connections: usize,
        max_conns_per_ip: usize,
        max_conns_per_actor: usize,
    ) -> Self {
        let max_connections = max_connections.max(1);
        let max_conns_per_ip = max_conns_per_ip.max(1);
        let max_conns_per_actor = max_conns_per_actor.max(1);
        let max_header_wait = compute_max_header_wait(max_connections);
        Self {
            max_connections,
            max_header_wait,
            max_conns_per_ip,
            max_conns_per_actor,
            counts: Mutex::new(ConnCounts::default()),
        }
    }

    /// Acquire a global connection slot and an optional provisional per-IP slot.
    ///
    /// Per-IP saturation does not reject at accept time so authenticated requests
    /// from the same peer IP can still parse headers and move to the per-actor bucket.
    pub(crate) fn try_acquire(
        self: &Arc<Self>,
        peer_ip: &str,
        provisional_ip: bool,
    ) -> Result<ConnectionPermit, ConnRejectReason> {
        let mut counts = self.counts.lock().unwrap_or_else(|e| e.into_inner());
        if counts.total >= self.max_connections {
            return Err(ConnRejectReason::GlobalLimit);
        }
        counts.total += 1;
        let ip = if provisional_ip {
            let ip_count = counts.per_ip.get(peer_ip).copied().unwrap_or(0);
            if ip_count < self.max_conns_per_ip {
                *counts.per_ip.entry(peer_ip.to_string()).or_insert(0) += 1;
                Some(peer_ip.to_string())
            } else {
                None
            }
        } else {
            None
        };
        let holds_header_slot = if counts.header_wait < self.max_header_wait {
            counts.header_wait += 1;
            true
        } else {
            false
        };
        Ok(ConnectionPermit {
            limiter: Arc::clone(self),
            ip,
            actor: None,
            holds_header_slot,
        })
    }

    #[cfg(test)]
    pub(crate) fn snapshot(&self) -> (usize, usize, usize, usize) {
        let counts = self.counts.lock().unwrap_or_else(|e| e.into_inner());
        (
            counts.total,
            counts.header_wait,
            counts.per_ip.len(),
            counts.per_actor.len(),
        )
    }
}

pub(crate) struct ConnectionPermit {
    limiter: Arc<ConnectionLimiter>,
    ip: Option<String>,
    actor: Option<String>,
    holds_header_slot: bool,
}

impl ConnectionPermit {
    pub(crate) fn holds_header_slot(&self) -> bool {
        self.holds_header_slot
    }

    pub(crate) fn release_header_slot(&mut self) {
        if self.holds_header_slot {
            self.holds_header_slot = false;
            let mut counts = self.limiter.counts.lock().unwrap_or_else(|e| e.into_inner());
            counts.header_wait = counts.header_wait.saturating_sub(1);
        }
    }

    /// Release any provisional per-IP slot (used for `/health` fast-path).
    pub(crate) fn release_ip(&mut self) {
        if let Some(ip) = self.ip.take() {
            let mut counts = self.limiter.counts.lock().unwrap_or_else(|e| e.into_inner());
            dec_map(&mut counts.per_ip, &ip);
        }
    }

    /// Ensure this unauthenticated connection holds a per-IP slot for `client_ip`.
    pub(crate) fn claim_or_swap_ip(&mut self, client_ip: &str) -> bool {
        if self.ip.as_deref() == Some(client_ip) {
            return true;
        }
        let mut counts = self.limiter.counts.lock().unwrap_or_else(|e| e.into_inner());
        let ip_count = counts.per_ip.get(client_ip).copied().unwrap_or(0);
        if ip_count >= self.limiter.max_conns_per_ip {
            return false;
        }
        if let Some(old_ip) = self.ip.take() {
            dec_map(&mut counts.per_ip, &old_ip);
        }
        *counts.per_ip.entry(client_ip.to_string()).or_insert(0) += 1;
        self.ip = Some(client_ip.to_string());
        true
    }

    /// Move an authenticated connection out of the unauthenticated per-IP bucket
    /// and account for it under `actor_key`.
    pub(crate) fn promote_to_actor(&mut self, actor_key: &str) -> bool {
        let mut counts = self.limiter.counts.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(old_ip) = self.ip.take() {
            dec_map(&mut counts.per_ip, &old_ip);
        }
        if self.actor.as_deref() == Some(actor_key) {
            return true;
        }
        let actor_count = counts.per_actor.get(actor_key).copied().unwrap_or(0);
        if actor_count >= self.limiter.max_conns_per_actor {
            return false;
        }
        if let Some(old_actor) = self.actor.take() {
            dec_map(&mut counts.per_actor, &old_actor);
        }
        *counts.per_actor.entry(actor_key.to_string()).or_insert(0) += 1;
        self.actor = Some(actor_key.to_string());
        true
    }
}

impl Drop for ConnectionPermit {
    fn drop(&mut self) {
        let mut counts = self.limiter.counts.lock().unwrap_or_else(|e| e.into_inner());
        counts.total = counts.total.saturating_sub(1);
        if self.holds_header_slot {
            counts.header_wait = counts.header_wait.saturating_sub(1);
        }
        if let Some(ip) = self.ip.take() {
            dec_map(&mut counts.per_ip, &ip);
        }
        if let Some(actor) = self.actor.take() {
            dec_map(&mut counts.per_actor, &actor);
        }
    }
}

fn write_reject_response(stream: &mut TcpStream, status: u16, msg: &str) {
    let body = format!(r#"{{"error":"{msg}"}}"#);
    let reason = if status == 408 {
        "Request Timeout"
    } else {
        "Service Unavailable"
    };
    let retry = if status == 503 {
        "Retry-After: 1\r\n"
    } else {
        ""
    };
    let raw = format!(
        "HTTP/1.1 {status} {reason}\r\n\
         Content-Type: application/json; charset=utf-8\r\n\
         {retry}\
         Content-Length: {}\r\n\
         Connection: close\r\n\r\n\
         {body}",
        body.len()
    );
    let _ = stream.set_nonblocking(true);
    let _ = stream.write(raw.as_bytes());
    let _ = stream.shutdown(Shutdown::Write);
}

/// Runtime configuration for [`TeamServer`].
#[derive(Debug, Clone)]
pub struct ServerConfig {
    pub host: String,
    pub port: u16,
    pub db_path: PathBuf,
    pub seed: bool,
    pub evidence_dir: PathBuf,
    pub web_dir: Option<PathBuf>,
    /// Public hub base URL used when constructing invite and join links (`TEAMD_PUBLIC_URL`).
    pub public_url: Option<String>,
    pub github_token: Option<String>,
    pub broker_url: Option<String>,
    pub broker_token: Option<String>,
    pub watchdog_sec: u64,
    /// Seconds between automatic GitHub syncs (`0` disables them; needs `github_token`).
    pub github_sync_sec: u64,
    pub require_cross_device: bool,
    pub sse_keepalive_sec: u64,
    /// Total deadline for receiving request line and headers (seconds).
    pub header_read_timeout_sec: u64,
    /// Maximum concurrent open client connections.
    pub max_connections: usize,
    /// Maximum concurrent unauthenticated open connections per client IP.
    pub max_conns_per_ip: usize,
    /// Maximum concurrent authenticated open connections per account or device.
    pub max_conns_per_actor: usize,
    /// Honor `X-Forwarded-For` from peers matching `trusted_proxy_ips`
    /// (loopback only when `trusted_proxy_ips` is empty).
    pub trust_proxy_headers: bool,
    /// Explicit trusted proxy IP/CIDR allowlist used when `trust_proxy_headers` is enabled.
    pub trusted_proxy_ips: Vec<String>,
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
            public_url: None,
            github_token: None,
            broker_url: None,
            broker_token: None,
            watchdog_sec: 15,
            github_sync_sec: 300,
            require_cross_device: false,
            sse_keepalive_sec: DEFAULT_SSE_KEEPALIVE_SEC,
            header_read_timeout_sec: DEFAULT_HEADER_READ_TIMEOUT_SEC,
            max_connections: DEFAULT_MAX_CONNECTIONS,
            max_conns_per_ip: DEFAULT_MAX_CONNS_PER_IP,
            max_conns_per_actor: DEFAULT_MAX_CONNS_PER_ACTOR,
            trust_proxy_headers: false,
            trusted_proxy_ips: Vec::new(),
            auth: AuthConfig::default(),
            relay_url: None,
            relay_key_file: None,
        }
    }
}

pub(crate) struct ServerState {
    pub(crate) db: Mutex<Connection>,
    pub(crate) db_path: PathBuf,
    /// Serializes GitHub syncs, which run on their own DB connection.
    pub(crate) github_sync_lock: Mutex<()>,
    pub(crate) bus: EventBus,
    pub(crate) web_dir: Option<PathBuf>,
    pub(crate) public_url: Option<String>,
    pub(crate) evidence_dir: PathBuf,
    pub(crate) github_client: Option<GitHubClient>,
    pub(crate) github_sync_every: Option<Duration>,
    pub(crate) broker_client: Option<BrokerClient>,
    pub(crate) require_cross_device: bool,
    pub(crate) sse_keepalive: Duration,
    pub(crate) header_read_timeout: Duration,
    pub(crate) conn_limiter: Arc<ConnectionLimiter>,
    pub(crate) trust_proxy_headers: bool,
    pub(crate) trusted_proxy_ips: Vec<TrustedProxy>,
    pub(crate) auth: AuthConfig,
    pub(crate) rate_limiter: Arc<LoginRateLimiter>,
    pub(crate) member_rate_limiter: Arc<MemberRateLimiter>,
    pub(crate) relay_status: Option<HostUplinkStatus>,
    pub(crate) dpop_replay: DpopReplayCache,
    pub(crate) local_token: LocalAccessToken,
    /// Central MCP gateway master key (ChaCha20-Poly1305, BB-10).
    pub(crate) gateway_key: mcp_gateway_registry::GatewayKey,
}

impl ServerState {
    pub(crate) fn authenticate_human(&self, req: &HttpRequest) -> Option<crate::auth::AuthIdentity> {
        let now = now_unix_sec();
        self.auth.authenticate_human_checked(req, |token| {
            let conn = self.db.lock().unwrap_or_else(|e| e.into_inner());
            is_session_token_revoked(&conn, token, now)
        })
    }

    pub(crate) fn publish(&self, reason: &str, extra: Option<Value>) {
        match extra {
            Some(Value::Object(map)) => self.bus.broadcast_with_extra(reason, Some(&map)),
            _ => self.bus.broadcast(reason),
        }
    }

    /// Run `work`, which waits on GitHub, without blocking other requests.
    ///
    /// Every request takes the `db` lock, so holding it across GitHub calls (up to 15 s
    /// each, several per area) would stall the whole hub. WAL mode lets the sync write
    /// through a second connection instead. A `:memory:` DB has only the shared one.
    pub(crate) fn with_github_db<T>(
        &self,
        work: impl FnOnce(&Connection) -> T,
    ) -> Result<T, db::DbError> {
        if self.db_path.as_os_str() == ":memory:" {
            let conn = self.db.lock().unwrap_or_else(|e| e.into_inner());
            return Ok(work(&conn));
        }
        let _sync = self.github_sync_lock.lock().unwrap_or_else(|e| e.into_inner());
        let conn = db::connect(&self.db_path)?;
        Ok(work(&conn))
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
        init_revoked_sessions_table(&conn)
            .map_err(|e| format!("failed to initialize revoked_sessions schema: {e}"))?;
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
        let gateway_key = mcp_gateway_registry::GatewayKey::load_or_create(&config.db_path)
            .map_err(|e| format!("failed to provision MCP gateway master key: {e}"))?;
        if auth.mode.cloudflare_enabled() {
            if auth.cf_team_domain.is_some() {
                let auth_warm = auth.clone();
                thread::spawn(move || {
                    let _ = auth_warm.warm_up_cf_jwks();
                });
            } else {
                eprintln!(
                    "[teamd] WARNING: Cloudflare Access sign-in is off until TEAMD_CF_TEAM_DOMAIN \
                     (or --cf-team-domain) is set; without it tokens cannot be verified."
                );
            }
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

        let public_url = match config
            .public_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(raw) => Some(
                normalize_public_url(raw)
                    .map_err(|e| format!("invalid public_url '{raw}': {e}"))?,
            ),
            None => None,
        };
        let trusted_proxy_ips = parse_trusted_proxy_list(&config.trusted_proxy_ips)?;

        let state = Arc::new(ServerState {
            db: Mutex::new(conn),
            db_path: config.db_path,
            github_sync_lock: Mutex::new(()),
            bus,
            web_dir: config.web_dir,
            public_url,
            evidence_dir: config.evidence_dir,
            github_client,
            github_sync_every: (config.github_sync_sec > 0)
                .then(|| Duration::from_secs(config.github_sync_sec)),
            broker_client,
            require_cross_device: config.require_cross_device,
            sse_keepalive: Duration::from_secs(config.sse_keepalive_sec.max(1)),
            header_read_timeout: Duration::from_secs(config.header_read_timeout_sec.max(1)),
            conn_limiter: Arc::new(ConnectionLimiter::new(
                config.max_connections,
                config.max_conns_per_ip,
                config.max_conns_per_actor,
            )),
            trust_proxy_headers: config.trust_proxy_headers,
            trusted_proxy_ips,
            auth,
            rate_limiter: Arc::new(LoginRateLimiter::default()),
            member_rate_limiter: Arc::new(MemberRateLimiter::default()),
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

/// Compact fingerprint of a project's GitHub-synced state, excluding sync timestamps,
/// so idle 5-minute polls do not force every open console to reload unchanged data.
fn github_sync_snapshot(conn: &Connection, project_id: &str, result: &Value) -> String {
    let areas: Vec<Value> = conn
        .prepare(
            "SELECT area_id, head_sha, ahead_by, behind_by, open_pr_number,
                    ci_status, mergeable_state, area_violation, pr_title, pr_summary
             FROM areas
             WHERE project_id = ?1
             ORDER BY area_id",
        )
        .and_then(|mut stmt| {
            let rows = stmt.query_map([project_id], |r| {
                Ok(json!([
                    r.get::<_, String>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, Option<i64>>(4)?,
                    r.get::<_, Option<String>>(5)?,
                    r.get::<_, Option<String>>(6)?,
                    r.get::<_, i64>(7)?,
                    r.get::<_, Option<String>>(8)?,
                    r.get::<_, Option<String>>(9)?,
                ]))
            })?;
            rows.collect::<Result<Vec<_>, _>>()
        })
        .unwrap_or_default();
    json!({
        "areas": areas,
        "synced_areas": result["synced_areas"],
        "drift_warnings": result["drift_warnings"],
        "violations": result["violations"],
        "remote_todos": result["remote_todos"],
        "errors": result["errors"],
    })
    .to_string()
}

fn should_publish_github_sync(
    last_snapshots: &mut HashMap<String, String>,
    project_id: &str,
    result: &Value,
    snapshot: String,
) -> bool {
    let linked = result["linked_tasks"].as_i64().unwrap_or(0);
    let merged = result["merged_tasks"].as_i64().unwrap_or(0);
    let prev = last_snapshots.insert(project_id.to_string(), snapshot.clone());
    // Publish on first observation, or whenever any synced field, area row, task link, or merge changed.
    linked > 0 || merged > 0 || prev.as_deref() != Some(snapshot.as_str())
}

/// Keep branches, pull requests and merged tasks up to date without anyone pressing sync.
fn start_github_sync(state: &Arc<ServerState>, stop: &Arc<AtomicBool>) {
    let (Some(client), Some(every)) = (state.github_client.clone(), state.github_sync_every) else {
        return;
    };
    let (state, stop) = (state.clone(), stop.clone());
    let run = move || {
        let mut last_problems: HashMap<String, String> = HashMap::new();
        let mut last_snapshots: HashMap<String, String> = HashMap::new();
        while !stop.load(Ordering::SeqCst) {
            let results = state
                .with_github_db(|conn| {
                    let synced = github_sync::sync_all_projects(conn, &client)?;
                    Ok::<_, rusqlite::Error>(
                        synced
                            .into_iter()
                            .map(|(project_id, result)| {
                                let snapshot = result
                                    .as_ref()
                                    .ok()
                                    .map(|r| github_sync_snapshot(conn, &project_id, r));
                                (project_id, result, snapshot)
                            })
                            .collect::<Vec<_>>(),
                    )
                })
                .and_then(|synced| synced.map_err(db::DbError::from));
            match results {
                Ok(results) => {
                    for (project_id, result, snapshot) in results {
                        let problem = match &result {
                            Ok(r) => r["errors"][0]["error"].as_str().map(String::from),
                            Err(message) => Some(message.clone()),
                        };
                        // An ongoing problem is worth one line, not one every few minutes.
                        if let Some(message) = &problem {
                            if last_problems.get(&project_id) != Some(message) {
                                eprintln!("[teamd] GitHub sync of {project_id}: {message}");
                            }
                        }
                        match problem {
                            Some(message) => last_problems.insert(project_id.clone(), message),
                            None => last_problems.remove(&project_id),
                        };
                        if let (Ok(r), Some(snap)) = (result, snapshot) {
                            if should_publish_github_sync(&mut last_snapshots, &project_id, &r, snap)
                            {
                                state.publish(
                                    "github_synced",
                                    Some(json!({"project_id": project_id})),
                                );
                            }
                        }
                    }
                }
                Err(e) => eprintln!("[teamd] GitHub sync could not use the database: {e}"),
            }
            let next = Instant::now() + every;
            while Instant::now() < next && !stop.load(Ordering::SeqCst) {
                thread::sleep(Duration::from_millis(500).min(every));
            }
        }
    };
    if let Err(e) = thread::Builder::new().name("teamd-github-sync".to_string()).spawn(run) {
        eprintln!("[teamd] automatic GitHub sync is off: {e}");
    }
}

fn run_accept_loop(listener: TcpListener, state: Arc<ServerState>, stop: Arc<AtomicBool>) {
    start_github_sync(&state, &stop);
    for incoming in listener.incoming() {
        if stop.load(Ordering::SeqCst) {
            break;
        }
        match incoming {
            Ok(mut stream) => {
                if stop.load(Ordering::SeqCst) {
                    break;
                }
                let accepted_at = Instant::now();
                let peer_ip = stream
                    .peer_addr()
                    .map(|a| a.ip().to_string())
                    .unwrap_or_else(|_| "unknown".to_string());
                let from_trusted_proxy = state.trust_proxy_headers
                    && is_trusted_proxy_peer(&peer_ip, &state.trusted_proxy_ips);
                let permit = match state.conn_limiter.try_acquire(&peer_ip, !from_trusted_proxy) {
                    Ok(p) => p,
                    Err(ConnRejectReason::GlobalLimit) => {
                        write_reject_response(&mut stream, 503, "too many concurrent connections");
                        continue;
                    }
                };
                let st = state.clone();
                if let Err(e) = thread::Builder::new()
                    .name("teamd-http-conn".to_string())
                    .spawn(move || {
                        handle_connection(stream, &st, peer_ip, permit, accepted_at);
                    })
                {
                    eprintln!("[teamd] failed to spawn connection handler: {e}");
                    thread::sleep(ACCEPT_ERR_BACKOFF);
                }
            }
            Err(_) => {
                if stop.load(Ordering::SeqCst) {
                    break;
                }
                thread::sleep(ACCEPT_ERR_BACKOFF);
            }
        }
    }
}

fn handle_connection(
    mut stream: TcpStream,
    state: &ServerState,
    peer_ip: String,
    mut permit: ConnectionPermit,
    accepted_at: Instant,
) {
    let header_timeout = if permit.holds_header_slot() {
        state.header_read_timeout
    } else {
        RESERVE_HEADER_READ_TIMEOUT
    };
    let header_deadline = accepted_at + header_timeout;
    let _ = stream.set_write_timeout(Some(BODY_IO_TIMEOUT));

    let req = match HttpRequest::parse_tcp_with_header_deadline_at(
        &mut stream,
        header_deadline,
        Some(BODY_IO_TIMEOUT),
    ) {
        Ok(r) => r,
        Err(HttpParseError::EmptyRequest) => return,
        Err(HttpParseError::RequestTimeout(msg)) => {
            let safe_msg = if msg.contains("body") {
                "request body read timed out"
            } else {
                "request header read timed out"
            };
            write_reject_response(&mut stream, 408, safe_msg);
            return;
        }
        Err(HttpParseError::BodyTooLarge(n)) => {
            let _ = HttpResponse::json(
                413,
                json!({"error": format!("Request body too large: {n} bytes")}),
            )
            .write_to(&mut stream);
            return;
        }
        Err(HttpParseError::HeadersTooLarge(msg)) => {
            let _ = HttpResponse::json(431, json!({"error": msg})).write_to(&mut stream);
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

    // Header reading is complete; free the header-wait slot immediately.
    permit.release_header_slot();

    // Strict `/api/me` boundary: accept ONLY `teamd_me_session` (never owner cookies,
    // local tokens, or device bearer tokens).
    if people::is_me_api_path(&req.path) {
        if req.method == "OPTIONS" {
            let _ = HttpResponse::empty(204).write_to(&mut stream);
            return;
        }
        if people::is_cross_site_for_me(&req, state.public_url.as_deref()) {
            let _ = cross_site_response().write_to(&mut stream);
            return;
        }
        let Some(raw_token) = extract_cookie(req.header("cookie"), ME_SESSION_COOKIE_NAME) else {
            let _ = unauthorized_response(&state.auth).write_to(&mut stream);
            return;
        };
        let session = {
            let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
            db::authenticate_person_session(&conn, raw_token, db::now_ms())
        };
        let Ok(Some(person)) = session else {
            let _ = unauthorized_response(&state.auth).write_to(&mut stream);
            return;
        };
        let person_id = person["person_id"].as_str().unwrap_or("").to_string();
        if !permit.promote_to_actor(&format!("person:{person_id}")) {
            write_reject_response(
                &mut stream,
                503,
                "too many concurrent connections for this account",
            );
            return;
        }
        if let Err(exceeded) = state.member_rate_limiter.check_request(&person_id) {
            let _ = exceeded.to_http_response().write_to(&mut stream);
            return;
        }
        let resp = people::handle_me_route(&req, state, raw_token, person);
        let _ = resp.write_to(&mut stream);
        return;
    }

    let is_health = req.method == "GET" && req.path == "/health";
    let require_sign_in = {
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        db::get_require_sign_in(&conn).unwrap_or(true)
            || db::has_active_people(&conn).unwrap_or(true)
    };
    let effective_required = state.auth.mode.is_enabled() || require_sign_in;
    let access = resolve_access(&req, state, &peer_ip);

    if let Some(actor_key) = access.actor_limit_key() {
        if !permit.promote_to_actor(&actor_key) {
            write_reject_response(
                &mut stream,
                503,
                "too many concurrent connections for this account",
            );
            return;
        }
    } else if is_health {
        permit.release_ip();
    } else {
        let client_ip = client_rate_key_with_proxies(
            &req,
            &peer_ip,
            state.trust_proxy_headers,
            &state.trusted_proxy_ips,
        );
        if !permit.claim_or_swap_ip(&client_ip) {
            write_reject_response(
                &mut stream,
                503,
                "too many concurrent connections from this client",
            );
            return;
        }
    }

    // A valid device token is a secret another site cannot have, so its holder may call
    // from anywhere. Cookies and the open mode prove nothing about who is asking.
    if req.method != "OPTIONS"
        && is_cross_site_request(&req)
        && !matches!(access, RequestAccess::Machine { .. })
    {
        let _ = cross_site_response().write_to(&mut stream);
        return;
    }

    if let Some(person_id) = access.member_person_id() {
        let member_allowed = matches!(
            (req.method.as_str(), req.path.as_str()),
            ("OPTIONS", _)
                | ("POST", "/heartbeat" | "/evidence" | "/join/preview" | "/join/redeem")
                | ("GET", "/join" | "/api/team/flow")
                | ("POST" | "GET" | "DELETE", "/mcp")
        );
        if !member_allowed {
            let resp = HttpResponse::json(
                403,
                json!({
                    "code": "member_route_forbidden",
                    "error": "Invited member devices may only access /mcp, /heartbeat, and /evidence.",
                }),
            );
            let _ = resp.write_to(&mut stream);
            return;
        }
        if req.method != "OPTIONS" {
            if let Err(exceeded) = state.member_rate_limiter.check_request(person_id) {
                let _ = exceeded.to_http_response().write_to(&mut stream);
                return;
            }
        }
    }

    if effective_required && !is_auth_exempt(&req.method, &req.path) {
        // Machine callers reaching `/api/access/*` or the MCP gateway registry
        // get an explicit 403 from the handler instead of the generic 401.
        let machine_on_access_route = matches!(access, RequestAccess::Machine { .. })
            && (req.path.starts_with("/api/access/")
                || req.path.starts_with("/api/mcp-gateway/"));
        let member_on_flow_route = access.member_person_id().is_some()
            && req.method == "GET"
            && req.path == "/api/team/flow";
        let on_push_route = req.path.starts_with("/api/push/");
        if !access.is_owner() && !machine_on_access_route && !member_on_flow_route && !on_push_route {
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
            Ok(r) => {
                let _ = mcp::clear_device_fingerprint(&conn, host_id);
                r
            }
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
    if let Some(resp) = people::handle_people_route(req, state, peer_ip, access, effective_required) {
        return resp;
    }
    if let Some(resp) = handle_mcp_gateway_route(req, state, access, effective_required) {
        return resp;
    }
    if let Some(resp) = push::handle_push_route(req, state, access) {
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
        "GET" => handle_get(req, state, access),
        "POST" => handle_post(req, state, peer_ip, access, effective_required),
        "PATCH" => handle_patch(req, state, access, effective_required),
        "DELETE" => handle_delete(req, state),
        other => HttpResponse::json(405, json!({"error": format!("Method not allowed: {other}")})),
    }
}
