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
use crate::mcp_gateway as mcp_gateway_registry;
use peers_relay::tunnel::{default_relay_key_path, HostUplinkHandle, HostUplinkStatus};
use rusqlite::{Connection, ErrorCode};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::net::{SocketAddr, TcpListener, TcpStream};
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
mod interactions;
mod mcp_gateway;
mod people;
mod routes_get;
mod routes_mutate;
mod routes_post;
#[cfg(test)]
mod people_tests;
#[cfg(test)]
mod tests;

use access::*;
use interactions::*;
use mcp_gateway::*;
pub(crate) use people::{is_loopback_url, normalize_public_url};
use routes_get::*;
use routes_mutate::*;
use routes_post::*;

pub const EMBEDDED_TEAM_HTML: &str = include_str!("../../../../web/team.html");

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
    /// Believe `X-Forwarded-For` from any peer, not only from a proxy on this machine.
    pub trust_proxy_headers: bool,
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
            trust_proxy_headers: false,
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
    pub(crate) trust_proxy_headers: bool,
    pub(crate) auth: AuthConfig,
    pub(crate) rate_limiter: Arc<LoginRateLimiter>,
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
            trust_proxy_headers: config.trust_proxy_headers,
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

    let require_sign_in = {
        let conn = state.db.lock().unwrap_or_else(|e| e.into_inner());
        db::get_require_sign_in(&conn).unwrap_or(true)
            || db::has_active_people(&conn).unwrap_or(true)
    };
    let effective_required = state.auth.mode.is_enabled() || require_sign_in;
    let access = resolve_access(&req, state, &peer_ip);

    // A valid device token is a secret another site cannot have, so its holder may call
    // from anywhere. Cookies and the open mode prove nothing about who is asking.
    if req.method != "OPTIONS"
        && is_cross_site_request(&req)
        && !matches!(access, RequestAccess::Machine { .. })
    {
        let _ = cross_site_response().write_to(&mut stream);
        return;
    }

    if access.member_person_id().is_some() {
        let member_allowed = matches!(
            (req.method.as_str(), req.path.as_str()),
            ("OPTIONS", _)
                | ("POST", "/heartbeat" | "/evidence" | "/join/preview" | "/join/redeem")
                | ("GET", "/join")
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
    }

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
        "POST" => handle_post(req, state, peer_ip, access),
        "PATCH" => handle_patch(req, state),
        "DELETE" => handle_delete(req, state),
        other => HttpResponse::json(405, json!({"error": format!("Method not allowed: {other}")})),
    }
}
