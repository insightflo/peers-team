//! Async Doriterm v1.13-compatible blind E2EE WebSocket + HTTP relay server.

use crate::wire::{
    self, base64url_encode, decode_batch, decode_close_code, decode_credit_bytes, decode_mux_frame,
    decode_pair_slot, encode_close, encode_credit, encode_data, encode_open, encode_pair_slot_ack,
    encode_pass_clock, is_valid_host_id, normalize_crockford_slot, parse_control_text,
    sanitize_close_code, verify_host_auth_reply, ControlText, MuxFrame, PairSlotAction,
    PairSlotSignature, AUTH_CHALLENGE_LEN, CLOSE_HOST_OFFLINE, CLOSE_INVALID_PAIR,
    CLOSE_MESSAGE_TOO_BIG, CLOSE_NORMAL, CLOSE_PROTOCOL_ERROR, CLOSE_RATE_LIMITED, CLOSE_REPLACED,
    CLOSE_TIMEOUT, CLOSE_UNAUTHORIZED, CREDIT_STEP_BYTES, MAX_DATA_PAYLOAD_BYTES,
    MAX_MESSAGE_BYTES, MAX_UNACKED_BYTES, MSG_BATCH, MSG_CLOSE, MSG_CREDIT, MSG_DATA,
    MSG_PAIR_SLOT, MSG_PASS, PAIR_STATUS_MALFORMED, PAIR_STATUS_REGISTERED, PAIR_STATUS_TAKEN,
    RELAY_CONTRACT_VERSION, RELAY_VERSION,
};
use futures_util::{SinkExt, StreamExt};
use rand::rngs::OsRng;
use rand::RngCore;
use serde::Serialize;
use std::borrow::Cow;
use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, watch};
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::tungstenite::protocol::{CloseFrame, WebSocketConfig};
use tokio_tungstenite::tungstenite::Message;

const PAIR_SLOT_TTL: Duration = Duration::from_secs(600);
const RATE_LIMIT_WINDOW: Duration = Duration::from_secs(600);
const PAIR_LOOKUP_SLOT_LIMIT: usize = 10;
const PAIR_LOOKUP_IP_LIMIT: usize = 3;
const PAIR_SESSION_SLOT_LIMIT: usize = 10;
const PAIR_SESSION_IP_LIMIT: usize = 3;
const MAX_RATE_LIMITER_BUCKETS: usize = 8_192;
const HTTP_HEAD_MAX_BYTES: usize = 16 * 1024;
const HTTP_HEAD_TIMEOUT: Duration = Duration::from_secs(10);

/// Runtime configuration for `RelayServer`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelayConfig {
    pub host: String,
    pub port: u16,
    pub public_origin: Option<String>,
    /// Trust `CF-Connecting-IP`, `X-Forwarded-For`, `X-Forwarded-Proto`, and `Host`
    /// headers from an upstream reverse proxy. Disabled by default so direct
    /// clients cannot spoof IPs or Ed25519 relay origins.
    pub trust_proxy_headers: bool,
    pub auth_timeout_ms: u64,
    pub pending_timeout_ms: u64,
    pub idle_timeout_ms: u64,
    pub max_active: usize,
    pub max_pending: usize,
}

impl Default for RelayConfig {
    fn default() -> Self {
        Self {
            host: "127.0.0.1".to_string(),
            port: 7788,
            public_origin: None,
            trust_proxy_headers: false,
            auth_timeout_ms: 10_000,
            pending_timeout_ms: 10_000,
            idle_timeout_ms: 90_000,
            max_active: 32,
            max_pending: 8,
        }
    }
}

/// Bound Doriterm-compatible blind E2EE relay server.
pub struct RelayServer {
    listener: TcpListener,
    local_addr: SocketAddr,
    config: Arc<RelayConfig>,
    state: Arc<Mutex<RelayInner>>,
}

impl RelayServer {
    /// Bind the TCP listener using `config.host` and `config.port`.
    pub async fn bind(config: RelayConfig) -> io::Result<Self> {
        let addr = format!("{}:{}", config.host, config.port);
        let listener = TcpListener::bind(&addr).await?;
        let local_addr = listener.local_addr()?;
        if !local_addr.ip().is_loopback()
            && config.public_origin.is_none()
            && !config.trust_proxy_headers
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "--public-origin (or --trust-proxy-headers behind a trusted reverse proxy) is required when binding to a non-loopback address",
            ));
        }
        Ok(Self {
            listener,
            local_addr,
            config: Arc::new(config),
            state: Arc::new(Mutex::new(RelayInner::default())),
        })
    }

    /// Return the actual bound socket address (useful when binding to port `0`).
    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    /// Serve HTTP & WebSocket traffic until `shutdown` resolves.
    pub async fn run<F>(self, shutdown: F) -> io::Result<()>
    where
        F: Future<Output = ()>,
    {
        let (shutdown_tx, mut shutdown_rx) = watch::channel(false);

        let reaper_state = Arc::clone(&self.state);
        let reaper_cfg = Arc::clone(&self.config);
        let mut reaper_rx = shutdown_tx.subscribe();
        let reaper_task = tokio::spawn(async move {
            let min_timeout = reaper_cfg.pending_timeout_ms.min(reaper_cfg.idle_timeout_ms);
            let tick_ms = (min_timeout / 4).clamp(25, 1_000);
            let mut interval = tokio::time::interval(Duration::from_millis(tick_ms));
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tokio::select! {
                    _ = interval.tick() => {
                        reap_expired(&reaper_state, &reaper_cfg);
                    }
                    _ = reaper_rx.changed() => {
                        if *reaper_rx.borrow() {
                            break;
                        }
                    }
                }
            }
        });

        tokio::pin!(shutdown);
        loop {
            tokio::select! {
                _ = &mut shutdown => {
                    let _ = shutdown_tx.send(true);
                    break;
                }
                accept_res = self.listener.accept() => {
                    match accept_res {
                        Ok((stream, peer_addr)) => {
                            let _ = stream.set_nodelay(true);
                            let state = Arc::clone(&self.state);
                            let config = Arc::clone(&self.config);
                            let local_addr = self.local_addr;
                            tokio::spawn(async move {
                                handle_tcp_connection(stream, peer_addr, local_addr, state, config).await;
                            });
                        }
                        Err(err) => {
                            eprintln!("[peers-relay] accept error: {err}");
                        }
                    }
                }
                _ = shutdown_rx.changed() => {
                    if *shutdown_rx.borrow() {
                        break;
                    }
                }
            }
        }

        let _ = reaper_task.await;
        shutdown_all_connections(&self.state);
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Internal State
// ---------------------------------------------------------------------------

enum WsOut {
    Binary(Vec<u8>),
    Text(String),
    Pong(Vec<u8>),
    Close(u16, &'static str),
}

#[derive(Clone)]
struct SocketHandle {
    tx: mpsc::UnboundedSender<WsOut>,
    stop_tx: watch::Sender<bool>,
}

impl SocketHandle {
    fn send_binary(&self, data: Vec<u8>) -> bool {
        self.tx.send(WsOut::Binary(data)).is_ok()
    }

    fn send_text(&self, text: String) -> bool {
        self.tx.send(WsOut::Text(text)).is_ok()
    }

    fn send_pong(&self, data: Vec<u8>) -> bool {
        self.tx.send(WsOut::Pong(data)).is_ok()
    }

    fn close(&self, code: u16, reason: &'static str) {
        let _ = self
            .tx
            .send(WsOut::Close(sanitize_close_code(code), reason));
        let _ = self.stop_tx.send(true);
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct HostCaps {
    credit: bool,
    batch: bool,
    pass: bool,
}

struct HostUplink {
    uplink_id: u64,
    sign_pub: [u8; 32],
    caps: HostCaps,
    handle: SocketHandle,
    bytes_sent: u64,
    bytes_acked: u64,
    last_activity: Instant,
    registered_slot: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SessionPhase {
    Pending,
    Active,
}

struct ClientSession {
    sid: u32,
    client_ip: String,
    supports_credit: bool,
    pair_slot: Option<String>,
    phase: SessionPhase,
    connected_at: Instant,
    last_activity: Instant,
    handle: SocketHandle,
    forwarded_to_host: u64,
    total_host_credited: u64,
    pending_credit_to_client: u64,
    sent_to_client_bytes: u64,
    client_acked_bytes: u64,
    pending_credit_to_host: u64,
}

struct Room {
    uplink: Option<HostUplink>,
    next_sid: u32,
    sessions: HashMap<u32, ClientSession>,
}

impl Room {
    fn new() -> Self {
        Self {
            uplink: None,
            next_sid: 1,
            sessions: HashMap::new(),
        }
    }

    fn pending_count(&self) -> usize {
        self.sessions
            .values()
            .filter(|s| s.phase == SessionPhase::Pending)
            .count()
    }

    fn active_count(&self) -> usize {
        self.sessions
            .values()
            .filter(|s| s.phase == SessionPhase::Active)
            .count()
    }

    fn allocate_sid(&mut self) -> u32 {
        loop {
            let sid = self.next_sid;
            self.next_sid = self.next_sid.wrapping_add(1);
            if self.next_sid == 0 {
                self.next_sid = 1;
            }
            if sid != 0 && !self.sessions.contains_key(&sid) {
                return sid;
            }
        }
    }

    /// Select the oldest pending session belonging to the source IP holding the
    /// greatest number of pending sessions.
    fn pick_pending_eviction_victim(&self) -> Option<u32> {
        let mut counts: HashMap<&str, usize> = HashMap::new();
        for s in self.sessions.values() {
            if s.phase == SessionPhase::Pending {
                *counts.entry(s.client_ip.as_str()).or_insert(0) += 1;
            }
        }
        let max_count = counts.values().copied().max()?;
        self.sessions
            .values()
            .filter(|s| {
                s.phase == SessionPhase::Pending
                    && counts.get(s.client_ip.as_str()).copied() == Some(max_count)
            })
            .min_by_key(|s| (s.connected_at, s.sid))
            .map(|s| s.sid)
    }
}

struct PairSlotEntry {
    host_id: String,
    uplink_id: u64,
    sign_pub: [u8; 32],
    noise_static_pub: [u8; 32],
    signed: Option<PairSlotSignature>,
    expires_at: Instant,
}

#[derive(Default)]
struct RateLimiter {
    buckets: HashMap<String, VecDeque<Instant>>,
}

impl RateLimiter {
    fn prune_key(deque: &mut VecDeque<Instant>, window: Duration, now: Instant) {
        while let Some(&front) = deque.front() {
            if now.saturating_duration_since(front) >= window {
                deque.pop_front();
            } else {
                break;
            }
        }
    }

    fn is_under_limit(&mut self, key: &str, limit: usize, window: Duration, now: Instant) -> bool {
        match self.buckets.get_mut(key) {
            Some(deque) => {
                Self::prune_key(deque, window, now);
                deque.len() < limit
            }
            None => limit > 0,
        }
    }

    fn record(&mut self, key: &str, window: Duration, now: Instant) {
        if !self.buckets.contains_key(key) && self.buckets.len() >= MAX_RATE_LIMITER_BUCKETS {
            self.prune_all(window, now);
            if self.buckets.len() >= MAX_RATE_LIMITER_BUCKETS {
                if let Some(oldest_key) = self
                    .buckets
                    .iter()
                    .min_by_key(|(_, deque)| deque.back().copied())
                    .map(|(k, _)| k.clone())
                {
                    self.buckets.remove(&oldest_key);
                }
            }
        }
        let deque = self.buckets.entry(key.to_string()).or_default();
        Self::prune_key(deque, window, now);
        deque.push_back(now);
    }

    fn prune_all(&mut self, window: Duration, now: Instant) {
        self.buckets.retain(|_, deque| {
            Self::prune_key(deque, window, now);
            !deque.is_empty()
        });
    }
}

#[derive(Default)]
struct RelayInner {
    next_uplink_id: u64,
    rooms: HashMap<String, Room>,
    pair_slots: HashMap<String, PairSlotEntry>,
    pair_lookup_slot: RateLimiter,
    pair_lookup_ip: RateLimiter,
    pair_session_slot: RateLimiter,
    pair_session_ip: RateLimiter,
}

impl RelayInner {
    fn next_uplink_id(&mut self) -> u64 {
        self.next_uplink_id = self.next_uplink_id.wrapping_add(1).max(1);
        self.next_uplink_id
    }

    fn clear_slot_for_uplink(&mut self, slot: &str, uplink_id: u64) {
        if self
            .pair_slots
            .get(slot)
            .is_some_and(|e| e.uplink_id == uplink_id)
        {
            self.pair_slots.remove(slot);
        }
    }

    /// Tear down the currently registered uplink for `host_id` if it matches `uplink_id`.
    /// Closes the uplink (if `uplink_close` is `Some`) and all its client sessions with `4404`.
    fn teardown_host_uplink(
        &mut self,
        host_id: &str,
        uplink_id: u64,
        uplink_close: Option<(u16, &'static str)>,
        client_reason: &'static str,
    ) {
        let should_remove = self
            .rooms
            .get(host_id)
            .and_then(|r| r.uplink.as_ref())
            .is_some_and(|u| u.uplink_id == uplink_id);
        if !should_remove {
            return;
        }
        if let Some(mut room) = self.rooms.remove(host_id) {
            if let Some(uplink) = room.uplink.take() {
                if let Some(slot) = uplink.registered_slot {
                    self.clear_slot_for_uplink(&slot, uplink.uplink_id);
                }
                if let Some((code, reason)) = uplink_close {
                    uplink.handle.close(code, reason);
                }
            }
            for (_, session) in room.sessions.drain() {
                session.handle.close(CLOSE_HOST_OFFLINE, client_reason);
            }
        }
    }
}

/// Queue a binary mux frame onto the host uplink while enforcing the 4 MiB
/// unacked backpressure ceiling. Returns `Err(())` if host backpressure overflowed.
fn send_host_frame(uplink: &mut HostUplink, frame: Vec<u8>) -> Result<(), ()> {
    let new_sent = uplink.bytes_sent.saturating_add(frame.len() as u64);
    if new_sent.saturating_sub(uplink.bytes_acked) > MAX_UNACKED_BYTES {
        return Err(());
    }
    uplink.bytes_sent = new_sent;
    let _ = uplink.handle.send_binary(frame);
    Ok(())
}

fn reap_expired(state: &Arc<Mutex<RelayInner>>, config: &RelayConfig) {
    let now = Instant::now();
    let pending_timeout = Duration::from_millis(config.pending_timeout_ms);
    let idle_timeout = Duration::from_millis(config.idle_timeout_ms);

    let mut inner = state.lock().unwrap();

    // 1. Prune expired pair slots.
    let expired_slots: Vec<(String, String, u64)> = inner
        .pair_slots
        .iter()
        .filter(|(_, e)| e.expires_at <= now)
        .map(|(k, e)| (k.clone(), e.host_id.clone(), e.uplink_id))
        .collect();
    for (slot, host_id, uplink_id) in expired_slots {
        inner.pair_slots.remove(&slot);
        if let Some(room) = inner.rooms.get_mut(&host_id) {
            if let Some(uplink) = room.uplink.as_mut() {
                if uplink.uplink_id == uplink_id && uplink.registered_slot.as_deref() == Some(&slot)
                {
                    uplink.registered_slot = None;
                }
            }
        }
    }

    // 2. Prune stale rate-limit windows.
    inner.pair_lookup_slot.prune_all(RATE_LIMIT_WINDOW, now);
    inner.pair_lookup_ip.prune_all(RATE_LIMIT_WINDOW, now);
    inner.pair_session_slot.prune_all(RATE_LIMIT_WINDOW, now);
    inner.pair_session_ip.prune_all(RATE_LIMIT_WINDOW, now);

    // 3. Reap idle hosts and idle/pending-expired client sessions.
    let mut hosts_to_teardown: Vec<(String, u64, &'static str)> = Vec::new();
    for (host_id, room) in inner.rooms.iter_mut() {
        let Some(uplink) = room.uplink.as_mut() else {
            continue;
        };
        if now.saturating_duration_since(uplink.last_activity) > idle_timeout {
            hosts_to_teardown.push((host_id.clone(), uplink.uplink_id, "idle timeout"));
            continue;
        }
        let mut expired_sids: Vec<(u32, &'static str)> = Vec::new();
        for (&sid, session) in room.sessions.iter() {
            if session.phase == SessionPhase::Pending
                && now.saturating_duration_since(session.connected_at) > pending_timeout
            {
                expired_sids.push((sid, "pending timeout"));
            } else if now.saturating_duration_since(session.last_activity) > idle_timeout {
                expired_sids.push((sid, "idle timeout"));
            }
        }
        for (sid, reason) in expired_sids {
            if let Some(session) = room.sessions.remove(&sid) {
                session.handle.close(CLOSE_TIMEOUT, reason);
                let frame = encode_close(sid, CLOSE_TIMEOUT);
                if send_host_frame(uplink, frame).is_err() {
                    hosts_to_teardown.push((
                        host_id.clone(),
                        uplink.uplink_id,
                        "backpressure exceeded",
                    ));
                    break;
                }
            }
        }
    }

    for (host_id, uplink_id, reason) in hosts_to_teardown {
        inner.teardown_host_uplink(&host_id, uplink_id, Some((CLOSE_TIMEOUT, reason)), "host offline");
    }
}

fn shutdown_all_connections(state: &Arc<Mutex<RelayInner>>) {
    let mut inner = state.lock().unwrap();
    for (_, mut room) in inner.rooms.drain() {
        if let Some(uplink) = room.uplink.take() {
            uplink.handle.close(CLOSE_NORMAL, "relay shutting down");
        }
        for (_, session) in room.sessions.drain() {
            session.handle.close(CLOSE_NORMAL, "relay shutting down");
        }
    }
    inner.pair_slots.clear();
}

// ---------------------------------------------------------------------------
// Single-Port HTTP + WebSocket Demultiplexing
// ---------------------------------------------------------------------------

struct PrefixStream {
    prefix: Vec<u8>,
    pos: usize,
    inner: TcpStream,
}

impl PrefixStream {
    fn new(prefix: Vec<u8>, inner: TcpStream) -> Self {
        Self {
            prefix,
            pos: 0,
            inner,
        }
    }
}

impl AsyncRead for PrefixStream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        if self.pos < self.prefix.len() {
            let avail = self.prefix.len() - self.pos;
            let to_copy = avail.min(buf.remaining());
            buf.put_slice(&self.prefix[self.pos..self.pos + to_copy]);
            self.pos += to_copy;
            if self.pos == self.prefix.len() {
                self.prefix.clear();
                self.prefix.shrink_to_fit();
                self.pos = 0;
            }
            return Poll::Ready(Ok(()));
        }
        Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl AsyncWrite for PrefixStream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

struct ParsedHttpRequest {
    method: String,
    path: String,
    query: String,
    headers: HashMap<String, String>,
    raw: Vec<u8>,
}

enum HttpHeadError {
    TooLarge,
    Malformed,
    Timeout,
    Io,
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

async fn read_http_head(stream: &mut TcpStream) -> Result<Option<ParsedHttpRequest>, HttpHeadError> {
    let mut raw = Vec::with_capacity(1024);
    let mut tmp = [0u8; 2048];

    let head_end = tokio::time::timeout(HTTP_HEAD_TIMEOUT, async {
        loop {
            if let Some(idx) = find_header_end(&raw) {
                return Ok(Some(idx));
            }
            if raw.len() >= HTTP_HEAD_MAX_BYTES {
                return Err(HttpHeadError::TooLarge);
            }
            let n = stream.read(&mut tmp).await.map_err(|_| HttpHeadError::Io)?;
            if n == 0 {
                if raw.is_empty() {
                    return Ok(None);
                }
                return Err(HttpHeadError::Malformed);
            }
            raw.extend_from_slice(&tmp[..n]);
            if raw.len() > HTTP_HEAD_MAX_BYTES && find_header_end(&raw).is_none() {
                return Err(HttpHeadError::TooLarge);
            }
        }
    })
    .await
    .map_err(|_| HttpHeadError::Timeout)??;

    let Some(head_end) = head_end else {
        return Ok(None);
    };
    let head_str = std::str::from_utf8(&raw[..head_end]).map_err(|_| HttpHeadError::Malformed)?;
    let mut lines = head_str.split("\r\n");
    let req_line = lines.next().ok_or(HttpHeadError::Malformed)?;
    let mut parts = req_line.split_whitespace();
    let method = parts.next().ok_or(HttpHeadError::Malformed)?.to_string();
    let target = parts.next().ok_or(HttpHeadError::Malformed)?;
    let version = parts.next().ok_or(HttpHeadError::Malformed)?;
    if !version.starts_with("HTTP/1.") {
        return Err(HttpHeadError::Malformed);
    }

    // Handle origin-form (`/v1/...`) and strip scheme+authority if absolute-form.
    let target_rel = if let Some(rest) = target
        .strip_prefix("http://")
        .or_else(|| target.strip_prefix("https://"))
    {
        match rest.find('/') {
            Some(idx) => &rest[idx..],
            None => "/",
        }
    } else {
        target
    };
    let (path, query) = match target_rel.split_once('?') {
        Some((p, q)) => (p.to_string(), q.to_string()),
        None => (target_rel.to_string(), String::new()),
    };

    let mut headers = HashMap::new();
    for line in lines {
        if line.is_empty() {
            continue;
        }
        let Some((name, val)) = line.split_once(':') else {
            return Err(HttpHeadError::Malformed);
        };
        let key = name.trim().to_ascii_lowercase();
        let val = val.trim();
        headers
            .entry(key)
            .and_modify(|existing: &mut String| {
                if !existing.is_empty() && !val.is_empty() {
                    existing.push_str(", ");
                    existing.push_str(val);
                }
            })
            .or_insert_with(|| val.to_string());
    }

    Ok(Some(ParsedHttpRequest {
        method,
        path,
        query,
        headers,
        raw,
    }))
}

async fn write_http_response(
    stream: &mut TcpStream,
    status: u16,
    reason: &str,
    content_type: Option<&str>,
    extra_headers: &[(&str, &str)],
    body: &[u8],
) {
    let mut resp = format!(
        "HTTP/1.1 {status} {reason}\r\nAccess-Control-Allow-Origin: *\r\nContent-Length: {}\r\nConnection: close\r\n",
        body.len()
    );
    if let Some(ct) = content_type {
        resp.push_str("Content-Type: ");
        resp.push_str(ct);
        resp.push_str("\r\n");
    }
    for (k, v) in extra_headers {
        resp.push_str(k);
        resp.push_str(": ");
        resp.push_str(v);
        resp.push_str("\r\n");
    }
    resp.push_str("\r\n");
    let _ = stream.write_all(resp.as_bytes()).await;
    if !body.is_empty() {
        let _ = stream.write_all(body).await;
    }
    let _ = stream.flush().await;
    let _ = stream.shutdown().await;
}

fn parse_query_params(query: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for pair in query.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (k, v) = match pair.split_once('=') {
            Some((k, v)) => (k, v),
            None => (pair, ""),
        };
        out.push((percent_decode(k), percent_decode(v)));
    }
    out
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn has_flag_1(params: &[(String, String)], key: &str) -> bool {
    params.iter().any(|(k, v)| k == key && v == "1")
}

fn get_param<'a>(params: &'a [(String, String)], key: &str) -> Option<&'a str> {
    params
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.as_str())
}

fn parse_canonical_ip(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 64 {
        return None;
    }
    trimmed.parse::<IpAddr>().ok().map(|ip| ip.to_string())
}

fn extract_client_ip(
    headers: &HashMap<String, String>,
    peer_addr: SocketAddr,
    trust_proxy_headers: bool,
) -> String {
    if trust_proxy_headers {
        if let Some(ip) = headers
            .get("cf-connecting-ip")
            .and_then(|v| parse_canonical_ip(v))
        {
            return ip;
        }
        if let Some(xff) = headers.get("x-forwarded-for") {
            // Take the rightmost valid IP (appended by our immediate trusted proxy),
            // never the client-spoofable leftmost entry.
            if let Some(ip) = xff.rsplit(',').find_map(parse_canonical_ip) {
                return ip;
            }
        }
    }
    peer_addr.ip().to_string()
}

fn is_valid_host_header(host: &str) -> bool {
    !host.is_empty()
        && host.len() <= 255
        && !host
            .bytes()
            .any(|b| b <= 0x20 || b == 0x7f || matches!(b, b'/' | b'\\' | b'@' | b'?' | b'#'))
}

fn derive_relay_origin(
    config_origin: Option<&str>,
    trust_proxy_headers: bool,
    headers: &HashMap<String, String>,
    local_addr: SocketAddr,
) -> String {
    if let Some(origin) = config_origin {
        return origin.trim_end_matches('/').to_string();
    }
    if trust_proxy_headers {
        let proto = headers
            .get("x-forwarded-proto")
            .and_then(|v| v.rsplit(',').next())
            .map(|v| v.trim().to_ascii_lowercase());
        let scheme = match proto.as_deref() {
            Some("https") | Some("wss") => "wss://",
            _ => "ws://",
        };
        let host = headers
            .get("host")
            .and_then(|v| v.split(',').next())
            .map(|v| v.trim())
            .filter(|v| is_valid_host_header(v))
            .map(|v| v.to_string())
            .unwrap_or_else(|| local_addr.to_string());
        return format!("{scheme}{host}");
    }
    // Untrusted direct connection: never accept client-controlled X-Forwarded-Proto
    // or arbitrary Host headers (prevents cross-origin Ed25519 signature reflection).
    if local_addr.ip().is_loopback() {
        let localhost_host = format!("localhost:{}", local_addr.port());
        if let Some(host) = headers.get("host").map(|v| v.trim()) {
            if host.eq_ignore_ascii_case(&localhost_host) {
                return format!("ws://{localhost_host}");
            }
        }
    }
    format!("ws://{local_addr}")
}

fn is_websocket_upgrade(headers: &HashMap<String, String>) -> bool {
    headers
        .get("upgrade")
        .is_some_and(|v| v.to_ascii_lowercase().contains("websocket"))
}

fn ws_config() -> WebSocketConfig {
    // Allow slightly above 1 MiB into our handler so messages > 1 MiB receive an
    // explicit 1009 CloseFrame, while capping extreme frames inside tungstenite.
    WebSocketConfig {
        max_message_size: Some(2 * 1024 * 1024),
        max_frame_size: Some(2 * 1024 * 1024),
        ..Default::default()
    }
}

#[derive(Serialize)]
struct HealthzResponse<'a> {
    ok: bool,
    version: &'a str,
    relay: &'a str,
    contract: &'a str,
    passes: &'a str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PairLookupResponse {
    host_id: String,
    noise_static_pub: String,
    sign_pub: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    expires_at: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    slot_sig: Option<String>,
}

async fn handle_tcp_connection(
    mut stream: TcpStream,
    peer_addr: SocketAddr,
    local_addr: SocketAddr,
    state: Arc<Mutex<RelayInner>>,
    config: Arc<RelayConfig>,
) {
    let req = match read_http_head(&mut stream).await {
        Ok(Some(r)) => r,
        Ok(None) => return,
        Err(HttpHeadError::TooLarge) => {
            write_http_response(
                &mut stream,
                431,
                "Request Header Fields Too Large",
                Some("application/json"),
                &[],
                br#"{"error":"headers_too_large"}"#,
            )
            .await;
            return;
        }
        Err(HttpHeadError::Malformed) => {
            write_http_response(
                &mut stream,
                400,
                "Bad Request",
                Some("application/json"),
                &[],
                br#"{"error":"bad_request"}"#,
            )
            .await;
            return;
        }
        Err(HttpHeadError::Timeout | HttpHeadError::Io) => return,
    };

    // CORS preflight on any path.
    if req.method == "OPTIONS" {
        write_http_response(
            &mut stream,
            204,
            "No Content",
            None,
            &[
                ("Access-Control-Allow-Methods", "GET, OPTIONS"),
                (
                    "Access-Control-Allow-Headers",
                    "Content-Type, Authorization",
                ),
                ("Access-Control-Max-Age", "86400"),
            ],
            b"",
        )
        .await;
        return;
    }

    if req.method != "GET" {
        write_http_response(
            &mut stream,
            405,
            "Method Not Allowed",
            Some("application/json"),
            &[("Allow", "GET, OPTIONS")],
            br#"{"error":"method_not_allowed"}"#,
        )
        .await;
        return;
    }

    // 1. GET /healthz
    if req.path == "/healthz" {
        let body = serde_json::to_vec(&HealthzResponse {
            ok: true,
            version: RELAY_VERSION,
            relay: "peers-relay",
            contract: RELAY_CONTRACT_VERSION,
            passes: "off",
        })
        .unwrap_or_default();
        write_http_response(
            &mut stream,
            200,
            "OK",
            Some("application/json"),
            &[("Cache-Control", "no-store")],
            &body,
        )
        .await;
        return;
    }

    // 2. GET /v1/pair/<slot>
    if let Some(raw_slot) = req.path.strip_prefix("/v1/pair/") {
        if raw_slot.contains('/') {
            write_http_response(
                &mut stream,
                404,
                "Not Found",
                Some("application/json"),
                &[],
                br#"{"error":"not_found"}"#,
            )
            .await;
            return;
        }
        let Some(slot_upper) = normalize_crockford_slot(raw_slot) else {
            write_http_response(
                &mut stream,
                400,
                "Bad Request",
                Some("application/json"),
                &[("Cache-Control", "no-store")],
                br#"{"error":"invalid_slot"}"#,
            )
            .await;
            return;
        };
        let client_ip = extract_client_ip(&req.headers, peer_addr, config.trust_proxy_headers);
        let lookup_result = {
            let now = Instant::now();
            let mut inner = state.lock().unwrap();
            let ip_ok = inner.pair_lookup_ip.is_under_limit(
                &client_ip,
                PAIR_LOOKUP_IP_LIMIT,
                RATE_LIMIT_WINDOW,
                now,
            );
            let slot_ok = inner.pair_lookup_slot.is_under_limit(
                &slot_upper,
                PAIR_LOOKUP_SLOT_LIMIT,
                RATE_LIMIT_WINDOW,
                now,
            );
            if !ip_ok || !slot_ok {
                Err(429u16)
            } else {
                inner
                    .pair_lookup_ip
                    .record(&client_ip, RATE_LIMIT_WINDOW, now);
                inner
                    .pair_lookup_slot
                    .record(&slot_upper, RATE_LIMIT_WINDOW, now);

                // Drop expired slot on access.
                if inner
                    .pair_slots
                    .get(&slot_upper)
                    .is_some_and(|e| e.expires_at <= now)
                {
                    inner.pair_slots.remove(&slot_upper);
                }

                match inner.pair_slots.get(&slot_upper) {
                    Some(entry) => Ok(PairLookupResponse {
                        host_id: entry.host_id.clone(),
                        noise_static_pub: base64url_encode(&entry.noise_static_pub),
                        sign_pub: base64url_encode(&entry.sign_pub),
                        expires_at: entry.signed.as_ref().map(|s| s.expires_at),
                        slot_sig: entry
                            .signed
                            .as_ref()
                            .map(|s| base64url_encode(&s.slot_sig)),
                    }),
                    None => Err(404u16),
                }
            }
        };

        match lookup_result {
            Ok(resp) => {
                let body = serde_json::to_vec(&resp).unwrap_or_default();
                write_http_response(
                    &mut stream,
                    200,
                    "OK",
                    Some("application/json"),
                    &[("Cache-Control", "no-store")],
                    &body,
                )
                .await;
            }
            Err(429) => {
                write_http_response(
                    &mut stream,
                    429,
                    "Too Many Requests",
                    Some("application/json"),
                    &[("Cache-Control", "no-store")],
                    br#"{"error":"rate_limited"}"#,
                )
                .await;
            }
            Err(_) => {
                write_http_response(
                    &mut stream,
                    404,
                    "Not Found",
                    Some("application/json"),
                    &[("Cache-Control", "no-store")],
                    br#"{"error":"not_found"}"#,
                )
                .await;
            }
        }
        return;
    }

    // 3. GET /v1/host/<hostId> (WebSocket)
    if let Some(host_id) = req.path.strip_prefix("/v1/host/") {
        if host_id.contains('/') {
            write_http_response(
                &mut stream,
                404,
                "Not Found",
                Some("application/json"),
                &[],
                br#"{"error":"not_found"}"#,
            )
            .await;
            return;
        }
        if !is_valid_host_id(host_id) {
            write_http_response(
                &mut stream,
                400,
                "Bad Request",
                Some("application/json"),
                &[],
                br#"{"error":"invalid_host_id"}"#,
            )
            .await;
            return;
        }
        if !is_websocket_upgrade(&req.headers) {
            write_http_response(
                &mut stream,
                426,
                "Upgrade Required",
                Some("application/json"),
                &[("Upgrade", "websocket")],
                br#"{"error":"upgrade_required"}"#,
            )
            .await;
            return;
        }
        let params = parse_query_params(&req.query);
        let caps = HostCaps {
            credit: has_flag_1(&params, "credit"),
            batch: has_flag_1(&params, "batch"),
            pass: has_flag_1(&params, "pass"),
        };
        let relay_origin = derive_relay_origin(
            config.public_origin.as_deref(),
            config.trust_proxy_headers,
            &req.headers,
            local_addr,
        );
        let host_id = host_id.to_string();
        let prefix = PrefixStream::new(req.raw, stream);
        let Ok(ws) = tokio_tungstenite::accept_async_with_config(prefix, Some(ws_config())).await
        else {
            return;
        };
        handle_host_ws(ws, host_id, relay_origin, caps, state, config).await;
        return;
    }

    // 4. GET /v1/client/<hostId> (WebSocket)
    if let Some(host_id) = req.path.strip_prefix("/v1/client/") {
        if host_id.contains('/') {
            write_http_response(
                &mut stream,
                404,
                "Not Found",
                Some("application/json"),
                &[],
                br#"{"error":"not_found"}"#,
            )
            .await;
            return;
        }
        if !is_valid_host_id(host_id) {
            write_http_response(
                &mut stream,
                400,
                "Bad Request",
                Some("application/json"),
                &[],
                br#"{"error":"invalid_host_id"}"#,
            )
            .await;
            return;
        }
        if !is_websocket_upgrade(&req.headers) {
            write_http_response(
                &mut stream,
                426,
                "Upgrade Required",
                Some("application/json"),
                &[("Upgrade", "websocket")],
                br#"{"error":"upgrade_required"}"#,
            )
            .await;
            return;
        }
        let params = parse_query_params(&req.query);
        let supports_credit = has_flag_1(&params, "credit");
        let pair_param = get_param(&params, "pair").map(|s| s.to_string());
        let client_ip = extract_client_ip(&req.headers, peer_addr, config.trust_proxy_headers);
        let host_id = host_id.to_string();
        let prefix = PrefixStream::new(req.raw, stream);
        let Ok(ws) = tokio_tungstenite::accept_async_with_config(prefix, Some(ws_config())).await
        else {
            return;
        };
        handle_client_ws(ws, host_id, client_ip, supports_credit, pair_param, state, config).await;
        return;
    }

    // 5. Fallback 404
    write_http_response(
        &mut stream,
        404,
        "Not Found",
        Some("application/json"),
        &[],
        br#"{"error":"not_found"}"#,
    )
    .await;
}

// ---------------------------------------------------------------------------
// WebSocket Writer Pump
// ---------------------------------------------------------------------------

type WsStream = tokio_tungstenite::WebSocketStream<PrefixStream>;

fn spawn_ws_writer(
    mut ws_tx: futures_util::stream::SplitSink<WsStream, Message>,
) -> (SocketHandle, tokio::task::JoinHandle<()>) {
    let (tx, mut rx) = mpsc::unbounded_channel::<WsOut>();
    let (stop_tx, _) = watch::channel(false);
    let task = tokio::spawn(async move {
        while let Some(item) = rx.recv().await {
            let res = match item {
                WsOut::Binary(data) => ws_tx.send(Message::Binary(data)).await,
                WsOut::Text(text) => ws_tx.send(Message::Text(text)).await,
                WsOut::Pong(data) => ws_tx.send(Message::Pong(data)).await,
                WsOut::Close(code, reason) => {
                    let frame = CloseFrame {
                        code: CloseCode::from(sanitize_close_code(code)),
                        reason: Cow::Borrowed(reason),
                    };
                    let _ = ws_tx.send(Message::Close(Some(frame))).await;
                    let _ = ws_tx.flush().await;
                    break;
                }
            };
            if res.is_err() {
                break;
            }
        }
        let _ = ws_tx.close().await;
    });
    (SocketHandle { tx, stop_tx }, task)
}

async fn send_close_and_finish(mut ws: WsStream, code: u16, reason: &'static str) {
    let frame = CloseFrame {
        code: CloseCode::from(sanitize_close_code(code)),
        reason: Cow::Borrowed(reason),
    };
    let _ = ws.send(Message::Close(Some(frame))).await;
    let _ = ws.flush().await;
    let _ = ws.close(None).await;
}

// ---------------------------------------------------------------------------
// Host Uplink Lifecycle (`/v1/host/<hostId>`)
// ---------------------------------------------------------------------------

async fn handle_host_ws(
    mut ws: WsStream,
    host_id: String,
    relay_origin: String,
    caps: HostCaps,
    state: Arc<Mutex<RelayInner>>,
    config: Arc<RelayConfig>,
) {
    // 1. Send 32 random bytes challenge immediately as first binary message.
    let mut challenge = [0u8; AUTH_CHALLENGE_LEN];
    OsRng.fill_bytes(&mut challenge);
    if ws.send(Message::Binary(challenge.to_vec())).await.is_err() {
        return;
    }

    // 2. Await 96-byte auth reply within `auth_timeout_ms`.
    let deadline = tokio::time::Instant::now() + Duration::from_millis(config.auth_timeout_ms);
    let auth_reply = loop {
        match tokio::time::timeout_at(deadline, ws.next()).await {
            Ok(Some(Ok(Message::Binary(data)))) => break Some(data),
            Ok(Some(Ok(Message::Ping(p)))) => {
                if ws.send(Message::Pong(p)).await.is_err() {
                    return;
                }
            }
            Ok(Some(Ok(Message::Pong(_)))) => continue,
            _ => break None,
        }
    };

    let Some(reply_bytes) = auth_reply else {
        send_close_and_finish(ws, CLOSE_UNAUTHORIZED, "auth timeout or missing reply").await;
        return;
    };

    let Ok(sign_pub) = verify_host_auth_reply(&relay_origin, &host_id, &challenge, &reply_bytes)
    else {
        send_close_and_finish(ws, CLOSE_UNAUTHORIZED, "invalid host signature").await;
        return;
    };

    // 3. Authenticated! Split WS and atomically install uplink (replacing any previous one).
    let (ws_tx, mut ws_rx) = ws.split();
    let (handle, writer_task) = spawn_ws_writer(ws_tx);
    let mut stop_rx = handle.stop_tx.subscribe();

    let uplink_id = {
        let mut inner = state.lock().unwrap();
        let uplink_id = inner.next_uplink_id();
        if let Some(old_uplink_id) = inner
            .rooms
            .get(&host_id)
            .and_then(|r| r.uplink.as_ref())
            .map(|u| u.uplink_id)
        {
            inner.teardown_host_uplink(
                &host_id,
                old_uplink_id,
                Some((CLOSE_REPLACED, "replaced by newer host uplink")),
                "host replaced",
            );
        }
        let mut room = Room::new();
        room.uplink = Some(HostUplink {
            uplink_id,
            sign_pub,
            caps,
            handle,
            bytes_sent: 0,
            bytes_acked: 0,
            last_activity: Instant::now(),
            registered_slot: None,
        });
        inner.rooms.insert(host_id.clone(), room);
        uplink_id
    };

    // 4. Read loop for host uplink messages.
    let mut close_override: Option<(u16, &'static str)> = None;
    loop {
        let next_msg = tokio::select! {
            biased;
            _ = stop_rx.changed() => {
                if *stop_rx.borrow() {
                    break;
                }
                continue;
            }
            msg = ws_rx.next() => msg,
        };

        let Some(msg_res) = next_msg else {
            break;
        };

        match msg_res {
            Ok(Message::Binary(data)) => {
                if data.len() > MAX_MESSAGE_BYTES {
                    close_override = Some((CLOSE_MESSAGE_TOO_BIG, "message exceeds 1 MiB"));
                    break;
                }
                if let Err(err_close) =
                    process_host_binary(&state, &config, &host_id, uplink_id, &data)
                {
                    close_override = Some(err_close);
                    break;
                }
            }
            Ok(Message::Text(text)) => {
                if let Err(err_close) = process_host_text(&state, &host_id, uplink_id, &text) {
                    close_override = Some(err_close);
                    break;
                }
            }
            Ok(Message::Ping(payload)) => {
                let mut inner = state.lock().unwrap();
                if let Some(uplink) = inner
                    .rooms
                    .get_mut(&host_id)
                    .and_then(|r| r.uplink.as_mut())
                    .filter(|u| u.uplink_id == uplink_id)
                {
                    uplink.last_activity = Instant::now();
                    let _ = uplink.handle.send_pong(payload);
                }
            }
            Ok(Message::Pong(_)) => {
                let mut inner = state.lock().unwrap();
                if let Some(uplink) = inner
                    .rooms
                    .get_mut(&host_id)
                    .and_then(|r| r.uplink.as_mut())
                    .filter(|u| u.uplink_id == uplink_id)
                {
                    uplink.last_activity = Instant::now();
                }
            }
            Ok(Message::Close(_)) | Ok(Message::Frame(_)) => break,
            Err(tokio_tungstenite::tungstenite::Error::Capacity(_)) => {
                close_override = Some((CLOSE_MESSAGE_TOO_BIG, "message exceeds size limit"));
                break;
            }
            Err(_) => break,
        }
    }

    // 5. Cleanup if this uplink is still the active one.
    {
        let mut inner = state.lock().unwrap();
        inner.teardown_host_uplink(&host_id, uplink_id, close_override, "host disconnected");
    }
    drop(ws_rx);
    let _ = writer_task.await;
}

fn process_host_text(
    state: &Arc<Mutex<RelayInner>>,
    host_id: &str,
    uplink_id: u64,
    text: &str,
) -> Result<(), (u16, &'static str)> {
    let ctrl = parse_control_text(text)
        .map_err(|_| (CLOSE_PROTOCOL_ERROR, "invalid host text control"))?;
    let mut inner = state.lock().unwrap();
    let Some(uplink) = inner
        .rooms
        .get_mut(host_id)
        .and_then(|r| r.uplink.as_mut())
        .filter(|u| u.uplink_id == uplink_id)
    else {
        return Ok(());
    };
    uplink.last_activity = Instant::now();
    match ctrl {
        ControlText::Ping => {
            let _ = uplink.handle.send_text("pong".to_string());
            Ok(())
        }
        ControlText::Ack(n) => {
            if n < uplink.bytes_acked || n > uplink.bytes_sent {
                return Err((CLOSE_PROTOCOL_ERROR, "invalid host ack counter"));
            }
            uplink.bytes_acked = n;
            Ok(())
        }
    }
}

fn validate_host_single_frame(
    frame: &MuxFrame<'_>,
    caps: HostCaps,
    sessions: &HashMap<u32, ClientSession>,
    batch_credit_acc: &mut HashMap<u32, u64>,
) -> Result<(), (u16, &'static str)> {
    match frame.msg_type {
        MSG_DATA => {
            if frame.sid == 0 {
                return Err((CLOSE_PROTOCOL_ERROR, "DATA requires sid > 0"));
            }
            Ok(())
        }
        MSG_CLOSE => {
            if frame.sid == 0 || decode_close_code(frame.payload).is_err() {
                return Err((CLOSE_PROTOCOL_ERROR, "invalid CLOSE frame"));
            }
            Ok(())
        }
        MSG_PAIR_SLOT => {
            if frame.sid != 0 || decode_pair_slot(frame.payload).is_err() {
                return Err((CLOSE_PROTOCOL_ERROR, "invalid PAIR_SLOT frame"));
            }
            Ok(())
        }
        MSG_CREDIT => {
            if !caps.credit || frame.sid == 0 {
                return Err((CLOSE_PROTOCOL_ERROR, "CREDIT requires ?credit=1 and sid > 0"));
            }
            let bytes = u64::from(
                decode_credit_bytes(frame.payload)
                    .map_err(|_| (CLOSE_PROTOCOL_ERROR, "invalid CREDIT payload"))?,
            );
            if let Some(session) = sessions.get(&frame.sid) {
                let acc = batch_credit_acc.entry(frame.sid).or_insert(0);
                let new_acc = acc
                    .checked_add(bytes)
                    .ok_or((CLOSE_PROTOCOL_ERROR, "CREDIT overflow"))?;
                let new_total = session
                    .total_host_credited
                    .checked_add(new_acc)
                    .ok_or((CLOSE_PROTOCOL_ERROR, "CREDIT overflow"))?;
                if new_total > session.forwarded_to_host {
                    return Err((CLOSE_PROTOCOL_ERROR, "CREDIT exceeds forwarded bytes"));
                }
                *acc = new_acc;
            }
            Ok(())
        }
        MSG_PASS => {
            if !caps.pass || frame.sid != 0 || !frame.payload.is_empty() {
                return Err((CLOSE_PROTOCOL_ERROR, "invalid PASS request"));
            }
            Ok(())
        }
        _ => Err((CLOSE_PROTOCOL_ERROR, "unsupported host mux frame type")),
    }
}

fn process_host_binary(
    state: &Arc<Mutex<RelayInner>>,
    config: &RelayConfig,
    host_id: &str,
    uplink_id: u64,
    raw: &[u8],
) -> Result<(), (u16, &'static str)> {
    let outer = decode_mux_frame(raw).map_err(|e| match e {
        wire::WireError::FrameTooLarge => (CLOSE_MESSAGE_TOO_BIG, "frame exceeds 1 MiB"),
        _ => (CLOSE_PROTOCOL_ERROR, "malformed mux frame"),
    })?;

    let mut inner = state.lock().unwrap();
    let caps = match inner
        .rooms
        .get_mut(host_id)
        .and_then(|r| r.uplink.as_mut())
        .filter(|u| u.uplink_id == uplink_id)
    {
        Some(u) => {
            u.last_activity = Instant::now();
            u.caps
        }
        None => return Ok(()),
    };

    if outer.msg_type == MSG_BATCH {
        if !caps.batch || outer.sid != 0 {
            return Err((CLOSE_PROTOCOL_ERROR, "BATCH requires ?batch=1 and sid=0"));
        }
        let frames =
            decode_batch(outer.payload).map_err(|_| (CLOSE_PROTOCOL_ERROR, "malformed BATCH"))?;
        // Validate EVERY frame before executing ANY.
        {
            let room = inner.rooms.get(host_id).unwrap();
            let mut batch_credit_acc = HashMap::new();
            for frame in &frames {
                validate_host_single_frame(frame, caps, &room.sessions, &mut batch_credit_acc)?;
            }
        }
        for frame in frames {
            execute_host_frame(&mut inner, config, host_id, uplink_id, frame)?;
        }
        Ok(())
    } else {
        {
            let room = inner.rooms.get(host_id).unwrap();
            let mut credit_acc = HashMap::new();
            validate_host_single_frame(&outer, caps, &room.sessions, &mut credit_acc)?;
        }
        execute_host_frame(&mut inner, config, host_id, uplink_id, outer)
    }
}

fn execute_host_frame(
    inner: &mut RelayInner,
    config: &RelayConfig,
    host_id: &str,
    uplink_id: u64,
    frame: MuxFrame<'_>,
) -> Result<(), (u16, &'static str)> {
    let now = Instant::now();
    match frame.msg_type {
        MSG_DATA => {
            // Check if session exists and whether it needs Pending -> Active promotion.
            let promotion_check = {
                let Some(room) = inner.rooms.get(host_id) else {
                    return Ok(());
                };
                if room.uplink.as_ref().map(|u| u.uplink_id) != Some(uplink_id) {
                    return Ok(());
                }
                let Some(session) = room.sessions.get(&frame.sid) else {
                    return Ok(());
                };
                if session.phase == SessionPhase::Pending {
                    Some((session.pair_slot.clone(), room.active_count()))
                } else {
                    None
                }
            };

            if let Some((pair_slot, active_count)) = promotion_check {
                let mut reject_rate_limit = active_count >= config.max_active;
                if !reject_rate_limit {
                    if let Some(ref slot) = pair_slot {
                        if inner.pair_session_slot.is_under_limit(
                            slot,
                            PAIR_SESSION_SLOT_LIMIT,
                            RATE_LIMIT_WINDOW,
                            now,
                        ) {
                            // Charge slot session budget ONLY on host's first DATA.
                            inner
                                .pair_session_slot
                                .record(slot, RATE_LIMIT_WINDOW, now);
                        } else {
                            reject_rate_limit = true;
                        }
                    }
                }
                if reject_rate_limit {
                    let room = inner.rooms.get_mut(host_id).unwrap();
                    if let Some(session) = room.sessions.remove(&frame.sid) {
                        session
                            .handle
                            .close(CLOSE_RATE_LIMITED, "active or pair budget exceeded");
                    }
                    if let Some(uplink) = room.uplink.as_mut() {
                        if send_host_frame(uplink, encode_close(frame.sid, CLOSE_RATE_LIMITED))
                            .is_err()
                        {
                            return Err((CLOSE_TIMEOUT, "host backpressure exceeded"));
                        }
                    }
                    return Ok(());
                }
                if let Some(session) = inner
                    .rooms
                    .get_mut(host_id)
                    .and_then(|r| r.sessions.get_mut(&frame.sid))
                {
                    session.phase = SessionPhase::Active;
                }
            }

            // Forward DATA payload to client while enforcing 4 MiB unacked ceiling.
            let room = inner.rooms.get_mut(host_id).unwrap();
            let mut backpressure_close = false;
            if let Some(session) = room.sessions.get_mut(&frame.sid) {
                let new_sent = session
                    .sent_to_client_bytes
                    .saturating_add(frame.payload.len() as u64);
                if new_sent.saturating_sub(session.client_acked_bytes) > MAX_UNACKED_BYTES {
                    backpressure_close = true;
                } else {
                    session.sent_to_client_bytes = new_sent;
                    let _ = session.handle.send_binary(frame.payload.to_vec());
                }
            }
            if backpressure_close {
                if let Some(session) = room.sessions.remove(&frame.sid) {
                    session
                        .handle
                        .close(CLOSE_TIMEOUT, "client backpressure exceeded");
                }
                if let Some(uplink) = room.uplink.as_mut() {
                    if send_host_frame(uplink, encode_close(frame.sid, CLOSE_TIMEOUT)).is_err() {
                        return Err((CLOSE_TIMEOUT, "host backpressure exceeded"));
                    }
                }
            }
            Ok(())
        }
        MSG_CLOSE => {
            let code = decode_close_code(frame.payload)
                .map_err(|_| (CLOSE_PROTOCOL_ERROR, "invalid CLOSE payload"))?;
            if let Some(room) = inner.rooms.get_mut(host_id) {
                if let Some(session) = room.sessions.remove(&frame.sid) {
                    session.handle.close(code, "closed by host");
                }
            }
            Ok(())
        }
        MSG_PAIR_SLOT => {
            let action = decode_pair_slot(frame.payload)
                .map_err(|_| (CLOSE_PROTOCOL_ERROR, "invalid PAIR_SLOT"))?;
            handle_pair_slot_action(inner, host_id, uplink_id, action, now)
        }
        MSG_CREDIT => {
            let bytes = u64::from(
                decode_credit_bytes(frame.payload)
                    .map_err(|_| (CLOSE_PROTOCOL_ERROR, "invalid CREDIT payload"))?,
            );
            let Some(room) = inner.rooms.get_mut(host_id) else {
                return Ok(());
            };
            let Some(session) = room.sessions.get_mut(&frame.sid) else {
                return Ok(());
            };
            let new_total = session
                .total_host_credited
                .checked_add(bytes)
                .ok_or((CLOSE_PROTOCOL_ERROR, "CREDIT overflow"))?;
            if new_total > session.forwarded_to_host {
                return Err((CLOSE_PROTOCOL_ERROR, "CREDIT exceeds forwarded bytes"));
            }
            session.total_host_credited = new_total;
            session.pending_credit_to_client += bytes;
            let full_drain = session.total_host_credited == session.forwarded_to_host;
            if session.pending_credit_to_client > 0
                && (session.pending_credit_to_client >= CREDIT_STEP_BYTES || full_drain)
            {
                let emit = session.pending_credit_to_client;
                session.pending_credit_to_client = 0;
                if session.supports_credit {
                    let _ = session.handle.send_text(format!("c:{emit}"));
                }
            }
            Ok(())
        }
        MSG_PASS => {
            let now_ms = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64;
            let reply = encode_pass_clock(now_ms);
            if let Some(uplink) = inner
                .rooms
                .get_mut(host_id)
                .and_then(|r| r.uplink.as_mut())
                .filter(|u| u.uplink_id == uplink_id)
            {
                if send_host_frame(uplink, reply).is_err() {
                    return Err((CLOSE_TIMEOUT, "host backpressure exceeded"));
                }
            }
            Ok(())
        }
        _ => Err((CLOSE_PROTOCOL_ERROR, "unsupported host mux frame")),
    }
}

fn handle_pair_slot_action(
    inner: &mut RelayInner,
    host_id: &str,
    uplink_id: u64,
    action: PairSlotAction,
    now: Instant,
) -> Result<(), (u16, &'static str)> {
    match action {
        PairSlotAction::Clear => {
            let prev = inner
                .rooms
                .get_mut(host_id)
                .and_then(|r| r.uplink.as_mut())
                .filter(|u| u.uplink_id == uplink_id)
                .and_then(|u| u.registered_slot.take());
            if let Some(prev_slot) = prev {
                inner.clear_slot_for_uplink(&prev_slot, uplink_id);
                let b = prev_slot.as_bytes();
                let slot_arr = [b[0], b[1], b[2]];
                let ack = encode_pair_slot_ack(PAIR_STATUS_REGISTERED, &slot_arr);
                if let Some(uplink) = inner
                    .rooms
                    .get_mut(host_id)
                    .and_then(|r| r.uplink.as_mut())
                    .filter(|u| u.uplink_id == uplink_id)
                {
                    if send_host_frame(uplink, ack).is_err() {
                        return Err((CLOSE_TIMEOUT, "host backpressure exceeded"));
                    }
                }
            }
            Ok(())
        }
        PairSlotAction::Malformed { slot } => {
            let ack = encode_pair_slot_ack(PAIR_STATUS_MALFORMED, &slot);
            if let Some(uplink) = inner
                .rooms
                .get_mut(host_id)
                .and_then(|r| r.uplink.as_mut())
                .filter(|u| u.uplink_id == uplink_id)
            {
                if send_host_frame(uplink, ack).is_err() {
                    return Err((CLOSE_TIMEOUT, "host backpressure exceeded"));
                }
            }
            Ok(())
        }
        PairSlotAction::Register {
            slot,
            noise_static_pub,
            signed,
        } => {
            let slot_str = std::str::from_utf8(&slot)
                .map_err(|_| (CLOSE_PROTOCOL_ERROR, "invalid slot utf8"))?
                .to_string();

            // Evict expired occupant before checking Taken.
            if inner
                .pair_slots
                .get(&slot_str)
                .is_some_and(|e| e.expires_at <= now)
            {
                inner.pair_slots.remove(&slot_str);
            }

            let taken_by_other = inner
                .pair_slots
                .get(&slot_str)
                .is_some_and(|e| e.uplink_id != uplink_id);
            if taken_by_other {
                let ack = encode_pair_slot_ack(PAIR_STATUS_TAKEN, &slot);
                if let Some(uplink) = inner
                    .rooms
                    .get_mut(host_id)
                    .and_then(|r| r.uplink.as_mut())
                    .filter(|u| u.uplink_id == uplink_id)
                {
                    if send_host_frame(uplink, ack).is_err() {
                        return Err((CLOSE_TIMEOUT, "host backpressure exceeded"));
                    }
                }
                return Ok(());
            }

            let (sign_pub, prev_slot) = {
                let Some(uplink) = inner
                    .rooms
                    .get_mut(host_id)
                    .and_then(|r| r.uplink.as_mut())
                    .filter(|u| u.uplink_id == uplink_id)
                else {
                    return Ok(());
                };
                let prev = uplink.registered_slot.replace(slot_str.clone());
                (uplink.sign_pub, prev)
            };

            if let Some(prev) = prev_slot {
                if prev != slot_str {
                    inner.clear_slot_for_uplink(&prev, uplink_id);
                }
            }

            inner.pair_slots.insert(
                slot_str,
                PairSlotEntry {
                    host_id: host_id.to_string(),
                    uplink_id,
                    sign_pub,
                    noise_static_pub,
                    signed,
                    expires_at: now + PAIR_SLOT_TTL,
                },
            );

            let ack = encode_pair_slot_ack(PAIR_STATUS_REGISTERED, &slot);
            if let Some(uplink) = inner
                .rooms
                .get_mut(host_id)
                .and_then(|r| r.uplink.as_mut())
                .filter(|u| u.uplink_id == uplink_id)
            {
                if send_host_frame(uplink, ack).is_err() {
                    return Err((CLOSE_TIMEOUT, "host backpressure exceeded"));
                }
            }
            Ok(())
        }
    }
}

// ---------------------------------------------------------------------------
// Client Session Lifecycle (`/v1/client/<hostId>`)
// ---------------------------------------------------------------------------

async fn handle_client_ws(
    ws: WsStream,
    host_id: String,
    client_ip: String,
    supports_credit: bool,
    pair_param: Option<String>,
    state: Arc<Mutex<RelayInner>>,
    config: Arc<RelayConfig>,
) {
    // Validate admission before spawning reader/writer loops so rejections send an
    // immediate clean close frame.
    let (ws_tx, mut ws_rx) = ws.split();
    let (handle, writer_task) = spawn_ws_writer(ws_tx);
    let mut stop_rx = handle.stop_tx.subscribe();

    let admission = admit_client_session(
        &state,
        &config,
        &host_id,
        client_ip,
        supports_credit,
        pair_param.as_deref(),
        handle,
    );

    let (uplink_id, sid) = match admission {
        Ok(ids) => ids,
        Err((handle, code, reason)) => {
            handle.close(code, reason);
            drop(handle);
            drop(ws_rx);
            let _ = writer_task.await;
            return;
        }
    };

    let mut client_close_code: u16 = 1006;
    let mut server_initiated_close: Option<(u16, &'static str)> = None;

    loop {
        let next_msg = tokio::select! {
            biased;
            _ = stop_rx.changed() => {
                if *stop_rx.borrow() {
                    break;
                }
                continue;
            }
            msg = ws_rx.next() => msg,
        };

        let Some(msg_res) = next_msg else {
            break;
        };

        match msg_res {
            Ok(Message::Binary(data)) => {
                if data.len() > MAX_DATA_PAYLOAD_BYTES {
                    server_initiated_close = Some((CLOSE_MESSAGE_TOO_BIG, "message exceeds 1 MiB"));
                    client_close_code = CLOSE_MESSAGE_TOO_BIG;
                    break;
                }
                if !forward_client_data(&state, &host_id, uplink_id, sid, &data) {
                    // Host disconnected or tripped backpressure; socket already signaled.
                    break;
                }
            }
            Ok(Message::Text(text)) => {
                if let Err((code, reason)) =
                    process_client_text(&state, &host_id, uplink_id, sid, &text)
                {
                    server_initiated_close = Some((code, reason));
                    client_close_code = code;
                    break;
                }
            }
            Ok(Message::Ping(payload)) => {
                let mut inner = state.lock().unwrap();
                if let Some(session) = inner
                    .rooms
                    .get_mut(&host_id)
                    .filter(|r| r.uplink.as_ref().map(|u| u.uplink_id) == Some(uplink_id))
                    .and_then(|r| r.sessions.get_mut(&sid))
                {
                    session.last_activity = Instant::now();
                    let _ = session.handle.send_pong(payload);
                }
            }
            Ok(Message::Pong(_)) => {
                let mut inner = state.lock().unwrap();
                if let Some(session) = inner
                    .rooms
                    .get_mut(&host_id)
                    .filter(|r| r.uplink.as_ref().map(|u| u.uplink_id) == Some(uplink_id))
                    .and_then(|r| r.sessions.get_mut(&sid))
                {
                    session.last_activity = Instant::now();
                }
            }
            Ok(Message::Close(frame)) => {
                client_close_code = frame.map(|f| u16::from(f.code)).unwrap_or(CLOSE_NORMAL);
                break;
            }
            Ok(Message::Frame(_)) => break,
            Err(tokio_tungstenite::tungstenite::Error::Capacity(_)) => {
                server_initiated_close = Some((CLOSE_MESSAGE_TOO_BIG, "message exceeds size limit"));
                client_close_code = CLOSE_MESSAGE_TOO_BIG;
                break;
            }
            Err(_) => break,
        }
    }

    // Remove session if still present and notify host with `3 CLOSE`.
    {
        let mut inner = state.lock().unwrap();
        let mut host_backpressure_trip = false;
        let removed = inner
            .rooms
            .get_mut(&host_id)
            .filter(|r| r.uplink.as_ref().map(|u| u.uplink_id) == Some(uplink_id))
            .and_then(|r| {
                let sess = r.sessions.remove(&sid)?;
                if let Some(uplink) = r.uplink.as_mut() {
                    if send_host_frame(uplink, encode_close(sid, client_close_code)).is_err() {
                        host_backpressure_trip = true;
                    }
                }
                Some(sess)
            });

        if let (Some(sess), Some((code, reason))) = (removed, server_initiated_close) {
            sess.handle.close(code, reason);
        }
        if host_backpressure_trip {
            inner.teardown_host_uplink(
                &host_id,
                uplink_id,
                Some((CLOSE_TIMEOUT, "host backpressure exceeded")),
                "host offline",
            );
        }
    }

    drop(ws_rx);
    let _ = writer_task.await;
}

fn admit_client_session(
    state: &Arc<Mutex<RelayInner>>,
    config: &RelayConfig,
    host_id: &str,
    client_ip: String,
    supports_credit: bool,
    pair_param: Option<&str>,
    handle: SocketHandle,
) -> Result<(u64, u32), (SocketHandle, u16, &'static str)> {
    let now = Instant::now();
    let mut inner = state.lock().unwrap();

    // 1. Host must have an active uplink.
    let uplink_id = match inner.rooms.get(host_id).and_then(|r| r.uplink.as_ref()) {
        Some(u) => u.uplink_id,
        None => return Err((handle, CLOSE_HOST_OFFLINE, "host offline")),
    };

    // 2. If `?pair=<slot>` is present, verify slot ownership and budgets.
    let pair_slot_normalized: Option<(String, [u8; 3])> = if let Some(raw_slot) = pair_param {
        let Some(slot_upper) = normalize_crockford_slot(raw_slot) else {
            return Err((handle, CLOSE_INVALID_PAIR, "invalid pairing slot"));
        };
        if inner
            .pair_slots
            .get(&slot_upper)
            .is_some_and(|e| e.expires_at <= now)
        {
            inner.pair_slots.remove(&slot_upper);
        }
        let valid_for_host = inner
            .pair_slots
            .get(&slot_upper)
            .is_some_and(|e| e.host_id == host_id && e.uplink_id == uplink_id);
        if !valid_for_host {
            return Err((
                handle,
                CLOSE_INVALID_PAIR,
                "pairing slot not registered to host",
            ));
        }

        let ip_ok = inner.pair_session_ip.is_under_limit(
            &client_ip,
            PAIR_SESSION_IP_LIMIT,
            RATE_LIMIT_WINDOW,
            now,
        );
        let slot_ok = inner.pair_session_slot.is_under_limit(
            &slot_upper,
            PAIR_SESSION_SLOT_LIMIT,
            RATE_LIMIT_WINDOW,
            now,
        );
        if !ip_ok || !slot_ok {
            return Err((
                handle,
                CLOSE_RATE_LIMITED,
                "pairing session rate limit exceeded",
            ));
        }
        // Charge per-IP session attempt budget on connect; slot session budget is
        // charged ONLY when the host sends its first DATA on this session.
        inner
            .pair_session_ip
            .record(&client_ip, RATE_LIMIT_WINDOW, now);
        let b = slot_upper.as_bytes();
        Some((slot_upper.clone(), [b[0], b[1], b[2]]))
    } else {
        None
    };

    if config.max_pending == 0 {
        return Err((handle, CLOSE_TIMEOUT, "pending pool disabled"));
    }

    // 3. Enforce pending pool cap via fair-IP eviction (evict oldest pending from
    //    the source IP holding the most pending sockets).
    let mut host_bp_exceeded = false;
    let mut rejected_handle: Option<SocketHandle> = None;
    let sid = {
        let room = inner.rooms.get_mut(host_id).unwrap();
        while room.pending_count() >= config.max_pending {
            let Some(victim_sid) = room.pick_pending_eviction_victim() else {
                break;
            };
            if let Some(victim) = room.sessions.remove(&victim_sid) {
                victim.handle.close(CLOSE_TIMEOUT, "pending pool evicted");
                if let Some(uplink) = room.uplink.as_mut() {
                    if send_host_frame(uplink, encode_close(victim_sid, CLOSE_TIMEOUT)).is_err() {
                        host_bp_exceeded = true;
                        break;
                    }
                }
            }
        }

        if host_bp_exceeded {
            rejected_handle = Some(handle);
            0
        } else {
            let sid = room.allocate_sid();
            let open_frame = encode_open(sid, pair_slot_normalized.as_ref().map(|(_, arr)| arr));
            if let Some(uplink) = room.uplink.as_mut() {
                if send_host_frame(uplink, open_frame).is_err() {
                    host_bp_exceeded = true;
                }
            }
            if host_bp_exceeded {
                rejected_handle = Some(handle);
            } else {
                room.sessions.insert(
                    sid,
                    ClientSession {
                        sid,
                        client_ip,
                        supports_credit,
                        pair_slot: pair_slot_normalized.map(|(s, _)| s),
                        phase: SessionPhase::Pending,
                        connected_at: now,
                        last_activity: now,
                        handle,
                        forwarded_to_host: 0,
                        total_host_credited: 0,
                        pending_credit_to_client: 0,
                        sent_to_client_bytes: 0,
                        client_acked_bytes: 0,
                        pending_credit_to_host: 0,
                    },
                );
            }
            sid
        }
    };

    if host_bp_exceeded {
        inner.teardown_host_uplink(
            host_id,
            uplink_id,
            Some((CLOSE_TIMEOUT, "host backpressure exceeded")),
            "host offline",
        );
        return Err((
            rejected_handle.expect("handle present on rejection"),
            CLOSE_HOST_OFFLINE,
            "host offline",
        ));
    }

    Ok((uplink_id, sid))
}

fn forward_client_data(
    state: &Arc<Mutex<RelayInner>>,
    host_id: &str,
    uplink_id: u64,
    sid: u32,
    payload: &[u8],
) -> bool {
    let mut inner = state.lock().unwrap();
    let mut host_bp_trip = false;
    let ok = {
        let Some(room) = inner.rooms.get_mut(host_id) else {
            return false;
        };
        let Some(uplink) = room.uplink.as_mut().filter(|u| u.uplink_id == uplink_id) else {
            return false;
        };
        let Some(session) = room.sessions.get_mut(&sid) else {
            return false;
        };
        session.last_activity = Instant::now();
        let frame = encode_data(sid, payload);
        if send_host_frame(uplink, frame).is_err() {
            host_bp_trip = true;
            false
        } else {
            session.forwarded_to_host = session
                .forwarded_to_host
                .saturating_add(payload.len() as u64);
            true
        }
    };
    if host_bp_trip {
        inner.teardown_host_uplink(
            host_id,
            uplink_id,
            Some((CLOSE_TIMEOUT, "host backpressure exceeded")),
            "host offline",
        );
    }
    ok
}

fn process_client_text(
    state: &Arc<Mutex<RelayInner>>,
    host_id: &str,
    uplink_id: u64,
    sid: u32,
    text: &str,
) -> Result<(), (u16, &'static str)> {
    let ctrl = parse_control_text(text)
        .map_err(|_| (CLOSE_PROTOCOL_ERROR, "invalid client text control"))?;
    let mut inner = state.lock().unwrap();
    let mut host_bp_trip = false;
    let res = {
        let Some(room) = inner.rooms.get_mut(host_id) else {
            return Ok(());
        };
        let Some(uplink) = room.uplink.as_mut().filter(|u| u.uplink_id == uplink_id) else {
            return Ok(());
        };
        let Some(session) = room.sessions.get_mut(&sid) else {
            return Ok(());
        };
        session.last_activity = Instant::now();
        match ctrl {
            ControlText::Ping => {
                let _ = session.handle.send_text("pong".to_string());
                Ok(())
            }
            ControlText::Ack(n) => {
                if n < session.client_acked_bytes || n > session.sent_to_client_bytes {
                    return Err((CLOSE_PROTOCOL_ERROR, "invalid client ack counter"));
                }
                let delta = n - session.client_acked_bytes;
                session.client_acked_bytes = n;
                if uplink.caps.credit && delta > 0 {
                    session.pending_credit_to_host += delta;
                    let full_drain = session.client_acked_bytes == session.sent_to_client_bytes;
                    if session.pending_credit_to_host >= CREDIT_STEP_BYTES || full_drain {
                        let mut remaining = session.pending_credit_to_host;
                        session.pending_credit_to_host = 0;
                        while remaining > 0 {
                            let chunk = remaining.min(u64::from(u32::MAX)) as u32;
                            remaining -= u64::from(chunk);
                            if send_host_frame(uplink, encode_credit(sid, chunk)).is_err() {
                                host_bp_trip = true;
                                break;
                            }
                        }
                    }
                }
                Ok(())
            }
        }
    };
    if host_bp_trip {
        inner.teardown_host_uplink(
            host_id,
            uplink_id,
            Some((CLOSE_TIMEOUT, "host backpressure exceeded")),
            "host offline",
        );
    }
    res
}

// ---------------------------------------------------------------------------
// Live HTTP & WebSocket E2E Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wire::{
        build_host_auth_message, encode_batch, encode_mux_frame, host_id_of, MAX_SAFE_INTEGER,
        MSG_OPEN, MSG_PAIR_SLOT_ACK,
    };
    use ring::rand::SystemRandom;
    use ring::signature::{Ed25519KeyPair, KeyPair};
    use tokio::sync::oneshot;
    use tokio_tungstenite::connect_async;
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    use tokio_tungstenite::tungstenite::http::HeaderValue;
    use tokio_tungstenite::MaybeTlsStream;

    type ClientWs = tokio_tungstenite::WebSocketStream<MaybeTlsStream<TcpStream>>;

    struct TestRelay {
        addr: SocketAddr,
        shutdown_tx: Option<oneshot::Sender<()>>,
        join: tokio::task::JoinHandle<io::Result<()>>,
    }

    impl TestRelay {
        async fn start(mut config: RelayConfig) -> Self {
            config.host = "127.0.0.1".to_string();
            config.port = 0;
            let server = RelayServer::bind(config).await.unwrap();
            let addr = server.local_addr();
            let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
            let join = tokio::spawn(async move {
                server
                    .run(async {
                        let _ = shutdown_rx.await;
                    })
                    .await
            });
            Self {
                addr,
                shutdown_tx: Some(shutdown_tx),
                join,
            }
        }

        fn origin(&self) -> String {
            format!("ws://{}", self.addr)
        }

        async fn stop(mut self) {
            if let Some(tx) = self.shutdown_tx.take() {
                let _ = tx.send(());
            }
            let _ = self.join.await;
        }
    }

    struct HostIdentity {
        kp: Ed25519KeyPair,
        sign_pub: [u8; 32],
        host_id: String,
    }

    impl HostIdentity {
        fn generate() -> Self {
            let rng = SystemRandom::new();
            let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
            let kp = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap();
            let mut sign_pub = [0u8; 32];
            sign_pub.copy_from_slice(kp.public_key().as_ref());
            let host_id = host_id_of(&sign_pub);
            Self {
                kp,
                sign_pub,
                host_id,
            }
        }

        fn sign_challenge(&self, origin: &str, challenge: &[u8; 32]) -> Vec<u8> {
            let msg = build_host_auth_message(origin, &self.host_id, challenge);
            let sig = self.kp.sign(&msg);
            let mut out = Vec::with_capacity(96);
            out.extend_from_slice(&self.sign_pub);
            out.extend_from_slice(sig.as_ref());
            out
        }
    }

    async fn http_raw(
        addr: SocketAddr,
        method: &str,
        path: &str,
        extra_headers: &[(&str, &str)],
    ) -> (u16, HashMap<String, String>, String) {
        let mut s = TcpStream::connect(addr).await.unwrap();
        let mut req = format!("{method} {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n");
        for (k, v) in extra_headers {
            req.push_str(&format!("{k}: {v}\r\n"));
        }
        req.push_str("\r\n");
        s.write_all(req.as_bytes()).await.unwrap();
        let mut raw = Vec::new();
        s.read_to_end(&mut raw).await.unwrap();
        let text = String::from_utf8(raw).unwrap();
        let (head, body) = text.split_once("\r\n\r\n").unwrap();
        let mut lines = head.split("\r\n");
        let status_line = lines.next().unwrap();
        let status: u16 = status_line
            .split_whitespace()
            .nth(1)
            .unwrap()
            .parse()
            .unwrap();
        let mut headers = HashMap::new();
        for l in lines {
            if let Some((k, v)) = l.split_once(':') {
                headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
            }
        }
        (status, headers, body.to_string())
    }

    async fn connect_authenticated_host(
        addr: SocketAddr,
        id: &HostIdentity,
        query: &str,
        origin_override: Option<&str>,
    ) -> ClientWs {
        let url = if query.is_empty() {
            format!("ws://{addr}/v1/host/{}", id.host_id)
        } else {
            format!("ws://{addr}/v1/host/{}?{query}", id.host_id)
        };
        let (mut ws, _) = connect_async(&url).await.unwrap();
        let challenge_msg = tokio::time::timeout(Duration::from_secs(2), ws.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let challenge_vec = match challenge_msg {
            Message::Binary(b) => b,
            other => panic!("expected 32-byte binary challenge, got {other:?}"),
        };
        assert_eq!(challenge_vec.len(), 32);
        let mut challenge = [0u8; 32];
        challenge.copy_from_slice(&challenge_vec);
        let origin = origin_override
            .map(|s| s.to_string())
            .unwrap_or_else(|| format!("ws://{addr}"));
        let reply = id.sign_challenge(&origin, &challenge);
        ws.send(Message::Binary(reply)).await.unwrap();
        // Send ping -> expect pong to confirm auth succeeded & uplink is active.
        ws.send(Message::Text("ping".to_string())).await.unwrap();
        let pong = tokio::time::timeout(Duration::from_secs(2), ws.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(pong, Message::Text("pong".to_string()));
        ws
    }

    async fn connect_client_with_ip(
        addr: SocketAddr,
        host_id: &str,
        query: &str,
        cf_ip: Option<&str>,
    ) -> ClientWs {
        let url = if query.is_empty() {
            format!("ws://{addr}/v1/client/{host_id}")
        } else {
            format!("ws://{addr}/v1/client/{host_id}?{query}")
        };
        let mut req = url.into_client_request().unwrap();
        if let Some(ip) = cf_ip {
            req.headers_mut()
                .insert("cf-connecting-ip", HeaderValue::from_str(ip).unwrap());
        }
        let (ws, _) = connect_async(req).await.unwrap();
        ws
    }

    async fn expect_close_code(ws: &mut ClientWs, expected: u16) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        loop {
            let msg = tokio::time::timeout_at(deadline, ws.next())
                .await
                .expect("timed out waiting for close frame");
            match msg {
                Some(Ok(Message::Close(Some(cf)))) => {
                    assert_eq!(
                        u16::from(cf.code),
                        expected,
                        "unexpected close code (reason: {})",
                        cf.reason
                    );
                    return;
                }
                Some(Ok(Message::Ping(_))) | Some(Ok(Message::Pong(_))) => continue,
                other => panic!("expected Close({expected}), got {other:?}"),
            }
        }
    }

    async fn next_binary(ws: &mut ClientWs) -> Vec<u8> {
        let msg = tokio::time::timeout(Duration::from_secs(2), ws.next())
            .await
            .expect("timed out waiting for binary message")
            .unwrap()
            .unwrap();
        match msg {
            Message::Binary(b) => b,
            other => panic!("expected Binary, got {other:?}"),
        }
    }

    async fn next_text(ws: &mut ClientWs) -> String {
        let msg = tokio::time::timeout(Duration::from_secs(2), ws.next())
            .await
            .expect("timed out waiting for text message")
            .unwrap()
            .unwrap();
        match msg {
            Message::Text(t) => t,
            other => panic!("expected Text, got {other:?}"),
        }
    }

    async fn next_mux(ws: &mut ClientWs) -> (u8, u32, Vec<u8>) {
        let raw = next_binary(ws).await;
        let f = decode_mux_frame(&raw).unwrap();
        (f.msg_type, f.sid, f.payload.to_vec())
    }

    #[tokio::test]
    async fn test_1_healthz_json_and_cors() {
        let relay = TestRelay::start(RelayConfig::default()).await;

        let (status, headers, body) = http_raw(relay.addr, "GET", "/healthz", &[]).await;
        assert_eq!(status, 200);
        assert_eq!(
            headers.get("access-control-allow-origin").map(String::as_str),
            Some("*")
        );
        assert_eq!(
            headers.get("content-type").map(String::as_str),
            Some("application/json")
        );
        let parsed: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(
            parsed,
            serde_json::json!({
                "ok": true,
                "version": env!("CARGO_PKG_VERSION"),
                "relay": "peers-relay",
                "contract": "1.13",
                "passes": "off"
            })
        );

        let (opt_status, opt_headers, _) = http_raw(relay.addr, "OPTIONS", "/healthz", &[]).await;
        assert_eq!(opt_status, 204);
        assert_eq!(
            opt_headers
                .get("access-control-allow-origin")
                .map(String::as_str),
            Some("*")
        );

        let (nf_status, _, _) = http_raw(relay.addr, "GET", "/does-not-exist", &[]).await;
        assert_eq!(nf_status, 404);

        relay.stop().await;
    }

    #[tokio::test]
    async fn test_2_host_auth_ed25519_and_replacement() {
        let relay = TestRelay::start(RelayConfig {
            auth_timeout_ms: 250,
            ..Default::default()
        })
        .await;
        let id = HostIdentity::generate();

        // 2a. Wrong origin -> 4403
        {
            let url = format!("ws://{}/v1/host/{}", relay.addr, id.host_id);
            let (mut ws, _) = connect_async(&url).await.unwrap();
            let ch = next_binary(&mut ws).await;
            let mut arr = [0u8; 32];
            arr.copy_from_slice(&ch);
            let bad_reply = id.sign_challenge("wss://wrong.origin", &arr);
            ws.send(Message::Binary(bad_reply)).await.unwrap();
            expect_close_code(&mut ws, CLOSE_UNAUTHORIZED).await;
        }

        // 2b. Bad signature bytes -> 4403
        {
            let url = format!("ws://{}/v1/host/{}", relay.addr, id.host_id);
            let (mut ws, _) = connect_async(&url).await.unwrap();
            let ch = next_binary(&mut ws).await;
            let mut arr = [0u8; 32];
            arr.copy_from_slice(&ch);
            let mut bad_reply = id.sign_challenge(&relay.origin(), &arr);
            bad_reply[95] ^= 0xff;
            ws.send(Message::Binary(bad_reply)).await.unwrap();
            expect_close_code(&mut ws, CLOSE_UNAUTHORIZED).await;
        }

        // 2c. Auth timeout -> 4403
        {
            let url = format!("ws://{}/v1/host/{}", relay.addr, id.host_id);
            let (mut ws, _) = connect_async(&url).await.unwrap();
            let _ch = next_binary(&mut ws).await;
            expect_close_code(&mut ws, CLOSE_UNAUTHORIZED).await;
        }

        // 2d. Valid auth, attach a client, then newer uplink replaces old (4409) & closes client (4404).
        let mut host1 = connect_authenticated_host(relay.addr, &id, "", None).await;
        let mut client = connect_client_with_ip(relay.addr, &id.host_id, "", None).await;
        let open_raw = next_binary(&mut host1).await;
        let open = decode_mux_frame(&open_raw).unwrap();
        assert_eq!(open.msg_type, MSG_OPEN);
        assert_eq!(open.sid, 1);

        let mut host2 = connect_authenticated_host(relay.addr, &id, "", None).await;
        expect_close_code(&mut host1, CLOSE_REPLACED).await;
        expect_close_code(&mut client, CLOSE_HOST_OFFLINE).await;

        // Verify host2 stays healthy.
        host2.send(Message::Text("ping".to_string())).await.unwrap();
        assert_eq!(next_text(&mut host2).await, "pong");

        relay.stop().await;
    }

    #[tokio::test]
    async fn test_3_offline_host_and_client_open_data_close() {
        let relay = TestRelay::start(RelayConfig::default()).await;
        let id = HostIdentity::generate();

        // Offline host -> 4404
        let mut offline_client = connect_client_with_ip(relay.addr, &id.host_id, "", None).await;
        expect_close_code(&mut offline_client, CLOSE_HOST_OFFLINE).await;

        // Live host -> client OPEN, DATA echo, CLOSE
        let mut host = connect_authenticated_host(relay.addr, &id, "pass=1", None).await;
        let mut client = connect_client_with_ip(relay.addr, &id.host_id, "", None).await;

        let open_raw = next_binary(&mut host).await;
        let open = decode_mux_frame(&open_raw).unwrap();
        assert_eq!(open.msg_type, MSG_OPEN);
        assert!(open.payload.is_empty());
        let sid = open.sid;

        client
            .send(Message::Binary(b"opaque-noise-msg-1".to_vec()))
            .await
            .unwrap();
        let data_raw = next_binary(&mut host).await;
        let data = decode_mux_frame(&data_raw).unwrap();
        assert_eq!(data.msg_type, MSG_DATA);
        assert_eq!(data.sid, sid);
        assert_eq!(data.payload, b"opaque-noise-msg-1");

        // Host echoes DATA (promotes Pending -> Active)
        host.send(Message::Binary(encode_data(sid, b"opaque-noise-msg-2")))
            .await
            .unwrap();
        assert_eq!(next_binary(&mut client).await, b"opaque-noise-msg-2");

        // Test `?pass=1` clock-only response
        host.send(Message::Binary(encode_mux_frame(MSG_PASS, 0, &[])))
            .await
            .unwrap();
        let pass_raw = next_binary(&mut host).await;
        let pass = decode_mux_frame(&pass_raw).unwrap();
        assert_eq!(pass.msg_type, MSG_PASS);
        assert_eq!(pass.sid, 0);
        assert_eq!(pass.payload.len(), 8);
        let relay_now_ms = u64::from_be_bytes(pass.payload.try_into().unwrap());
        assert!(relay_now_ms > 1_700_000_000_000);

        // Host closes session with 4401
        host.send(Message::Binary(encode_close(sid, 4401)))
            .await
            .unwrap();
        expect_close_code(&mut client, 4401).await;

        relay.stop().await;
    }

    #[tokio::test]
    async fn test_4_pair_slots_lookup_rate_limit_and_client_pair_admission() {
        let relay = TestRelay::start(RelayConfig {
            trust_proxy_headers: true,
            ..Default::default()
        })
        .await;
        let id1 = HostIdentity::generate();
        let id2 = HostIdentity::generate();

        let mut host1 = connect_authenticated_host(relay.addr, &id1, "", None).await;
        let mut host2 = connect_authenticated_host(relay.addr, &id2, "", None).await;

        // 4a. Malformed length -> PAIR_SLOT_ACK status=2
        host1
            .send(Message::Binary(encode_mux_frame(
                MSG_PAIR_SLOT,
                0,
                b"7K9short",
            )))
            .await
            .unwrap();
        let ack_raw = next_binary(&mut host1).await;
        let ack = decode_mux_frame(&ack_raw).unwrap();
        assert_eq!(ack.msg_type, MSG_PAIR_SLOT_ACK);
        assert_eq!(ack.payload, &[PAIR_STATUS_MALFORMED, b'7', b'K', b'9']);

        // 4b. Malformed expiresAt > 2^53-1 -> status=2
        let mut bad_signed = Vec::new();
        bad_signed.extend_from_slice(b"7K9");
        bad_signed.extend_from_slice(&[0x11u8; 32]);
        bad_signed.extend_from_slice(&(MAX_SAFE_INTEGER + 1).to_be_bytes());
        bad_signed.extend_from_slice(&[0x22u8; 64]);
        host1
            .send(Message::Binary(encode_mux_frame(
                MSG_PAIR_SLOT,
                0,
                &bad_signed,
            )))
            .await
            .unwrap();
        let (_, _, ack_payload) = next_mux(&mut host1).await;
        assert_eq!(ack_payload, vec![PAIR_STATUS_MALFORMED, b'7', b'K', b'9']);

        // 4c. Valid v1.9 signed 107B slot registration -> status=0
        let noise_pub = [0x44u8; 32];
        let slot_sig = [0x55u8; 64];
        let expires_at: u64 = 1_893_456_000_000;
        let mut signed_payload = Vec::new();
        signed_payload.extend_from_slice(b"7K9");
        signed_payload.extend_from_slice(&noise_pub);
        signed_payload.extend_from_slice(&expires_at.to_be_bytes());
        signed_payload.extend_from_slice(&slot_sig);
        host1
            .send(Message::Binary(encode_mux_frame(
                MSG_PAIR_SLOT,
                0,
                &signed_payload,
            )))
            .await
            .unwrap();
        let (_, _, ack_payload) = next_mux(&mut host1).await;
        assert_eq!(ack_payload, vec![PAIR_STATUS_REGISTERED, b'7', b'K', b'9']);

        // 4d. Host2 tries to take same slot -> status=1 (Taken)
        let mut h2_payload = Vec::new();
        h2_payload.extend_from_slice(b"7K9");
        h2_payload.extend_from_slice(&[0x77u8; 32]);
        host2
            .send(Message::Binary(encode_mux_frame(
                MSG_PAIR_SLOT,
                0,
                &h2_payload,
            )))
            .await
            .unwrap();
        let (_, _, ack_payload) = next_mux(&mut host2).await;
        assert_eq!(ack_payload, vec![PAIR_STATUS_TAKEN, b'7', b'K', b'9']);

        // 4e. GET /v1/pair/7k9 (lowercase normalized) -> 200 JSON with signed fields
        let (status, headers, body) = http_raw(
            relay.addr,
            "GET",
            "/v1/pair/7k9",
            &[("cf-connecting-ip", "203.0.113.10")],
        )
        .await;
        assert_eq!(status, 200);
        assert_eq!(
            headers.get("access-control-allow-origin").map(String::as_str),
            Some("*")
        );
        let j: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(j["hostId"], id1.host_id);
        assert_eq!(j["noiseStaticPub"], base64url_encode(&noise_pub));
        assert_eq!(j["signPub"], base64url_encode(&id1.sign_pub));
        assert_eq!(j["expiresAt"], expires_at);
        assert_eq!(j["slotSig"], base64url_encode(&slot_sig));

        // 4f. Invalid Crockford slot (`I00`) -> 400
        let (bad_status, _, _) = http_raw(
            relay.addr,
            "GET",
            "/v1/pair/I00",
            &[("cf-connecting-ip", "203.0.113.10")],
        )
        .await;
        assert_eq!(bad_status, 400);

        // 4g. Per-IP lookup rate limit: 3 per 10 min -> 4th from same IP gets 429!
        for _ in 0..2 {
            let (s, _, _) = http_raw(
                relay.addr,
                "GET",
                "/v1/pair/7K9",
                &[("cf-connecting-ip", "203.0.113.10")],
            )
            .await;
            assert_eq!(s, 200);
        }
        let (rl_status, _, _) = http_raw(
            relay.addr,
            "GET",
            "/v1/pair/7K9",
            &[("cf-connecting-ip", "203.0.113.10")],
        )
        .await;
        assert_eq!(rl_status, 429);

        // 4h. Client `?pair=ZZZ` (wrong slot) -> 4410; `?pair=7K9` on host2 -> 4410
        let mut wrong_slot_client =
            connect_client_with_ip(relay.addr, &id1.host_id, "pair=ZZZ", Some("198.51.100.1"))
                .await;
        expect_close_code(&mut wrong_slot_client, CLOSE_INVALID_PAIR).await;

        let mut wrong_host_client =
            connect_client_with_ip(relay.addr, &id2.host_id, "pair=7K9", Some("198.51.100.1"))
                .await;
        expect_close_code(&mut wrong_host_client, CLOSE_INVALID_PAIR).await;

        // 4i. Valid `?pair=7K9` on host1 -> host receives OPEN with 3-byte slot payload `7K9`
        let mut pair_client =
            connect_client_with_ip(relay.addr, &id1.host_id, "pair=7K9", Some("198.51.100.2"))
                .await;
        let (open_type, _, open_payload) = next_mux(&mut host1).await;
        assert_eq!(open_type, MSG_OPEN);
        assert_eq!(open_payload, b"7K9");
        let _ = pair_client.close(None).await;

        // 4j. Unsigned 35B slot registration on host2 -> omits expiresAt/slotSig in JSON
        let mut unsigned_h2 = Vec::new();
        unsigned_h2.extend_from_slice(b"M4Q");
        unsigned_h2.extend_from_slice(&[0x88u8; 32]);
        host2
            .send(Message::Binary(encode_mux_frame(
                MSG_PAIR_SLOT,
                0,
                &unsigned_h2,
            )))
            .await
            .unwrap();
        let (_, _, ack_payload) = next_mux(&mut host2).await;
        assert_eq!(ack_payload, vec![PAIR_STATUS_REGISTERED, b'M', b'4', b'Q']);
        let (s2, _, body2) = http_raw(
            relay.addr,
            "GET",
            "/v1/pair/M4Q",
            &[("cf-connecting-ip", "203.0.113.99")],
        )
        .await;
        assert_eq!(s2, 200);
        let j2: serde_json::Value = serde_json::from_str(&body2).unwrap();
        assert_eq!(j2["hostId"], id2.host_id);
        assert!(j2.get("expiresAt").is_none());
        assert!(j2.get("slotSig").is_none());

        // 4k. Empty PAIR_SLOT clears slot and emits ACK status=0 + slot -> subsequent GET 404
        host1
            .send(Message::Binary(encode_mux_frame(MSG_PAIR_SLOT, 0, &[])))
            .await
            .unwrap();
        // Drain client CLOSE frame if it raced ahead of PAIR_SLOT_ACK.
        let mut clr_ack_payload = None;
        for _ in 0..3 {
            let (ty, _, payload) = next_mux(&mut host1).await;
            if ty == MSG_PAIR_SLOT_ACK {
                clr_ack_payload = Some(payload);
                break;
            }
        }
        assert_eq!(
            clr_ack_payload,
            Some(vec![PAIR_STATUS_REGISTERED, b'7', b'K', b'9'])
        );
        let (gone_status, _, _) = http_raw(
            relay.addr,
            "GET",
            "/v1/pair/7K9",
            &[("cf-connecting-ip", "203.0.113.50")],
        )
        .await;
        assert_eq!(gone_status, 404);

        relay.stop().await;
    }

    #[tokio::test]
    async fn test_5_credit_and_batch_and_nested_batch_rejection() {
        let relay = TestRelay::start(RelayConfig::default()).await;
        let id = HostIdentity::generate();

        let mut host =
            connect_authenticated_host(relay.addr, &id, "credit=1&batch=1", None).await;
        let mut client =
            connect_client_with_ip(relay.addr, &id.host_id, "credit=1", None).await;

        let (_, sid, _) = next_mux(&mut host).await;

        // Client sends 80 KiB in two messages so we test 64 KiB step + full-drain coalescing.
        let chunk1 = vec![0xAAu8; 40_960];
        let chunk2 = vec![0xBBu8; 40_960];
        client.send(Message::Binary(chunk1)).await.unwrap();
        client.send(Message::Binary(chunk2)).await.unwrap();
        let _d1 = next_binary(&mut host).await;
        let _d2 = next_binary(&mut host).await;

        // Host sends BATCH containing DATA + partial CREDIT(32 KiB) + CREDIT(32 KiB) (=64 KiB step!)
        // + final CREDIT(16 KiB) (full drain of 80 KiB!).
        let batch = encode_batch(&[
            encode_data(sid, b"batched-hello"),
            encode_credit(sid, 32_768),
            encode_credit(sid, 32_768),
            encode_credit(sid, 16_384),
        ]);
        host.send(Message::Binary(batch)).await.unwrap();

        // Client receives DATA first, then c:65536 (step), then c:16384 (full drain).
        assert_eq!(next_binary(&mut client).await, b"batched-hello");
        assert_eq!(next_text(&mut client).await, "c:65536");
        assert_eq!(next_text(&mut client).await, "c:16384");

        // Now test Relay -> Host CREDIT driven by client `a:<total>`.
        client
            .send(Message::Text("a:13".to_string()))
            .await
            .unwrap();
        let credit_raw = next_binary(&mut host).await;
        let credit_frame = decode_mux_frame(&credit_raw).unwrap();
        assert_eq!(credit_frame.msg_type, MSG_CREDIT);
        assert_eq!(credit_frame.sid, sid);
        assert_eq!(decode_credit_bytes(credit_frame.payload).unwrap(), 13);

        // Nested BATCH -> close uplink 4402 (and close client 4404).
        let inner_batch = encode_batch(&[encode_data(sid, b"x")]);
        let nested_batch = encode_batch(&[inner_batch]);
        host.send(Message::Binary(nested_batch)).await.unwrap();
        expect_close_code(&mut host, CLOSE_PROTOCOL_ERROR).await;
        expect_close_code(&mut client, CLOSE_HOST_OFFLINE).await;

        relay.stop().await;
    }

    #[tokio::test]
    async fn test_6_ping_pong_pending_fair_ip_eviction_and_ack_flow_control() {
        let relay = TestRelay::start(RelayConfig {
            trust_proxy_headers: true,
            max_pending: 3,
            max_active: 2,
            ..Default::default()
        })
        .await;
        let id = HostIdentity::generate();

        let mut host = connect_authenticated_host(relay.addr, &id, "", None).await;

        // Fill pending pool (max_pending = 3): 2 from IP-A, 1 from IP-B.
        let mut ca1 =
            connect_client_with_ip(relay.addr, &id.host_id, "", Some("10.0.0.1")).await;
        let (_, open_a1_sid, _) = next_mux(&mut host).await;
        let mut ca2 =
            connect_client_with_ip(relay.addr, &id.host_id, "", Some("10.0.0.1")).await;
        let (_, open_a2_sid, _) = next_mux(&mut host).await;
        let mut cb1 =
            connect_client_with_ip(relay.addr, &id.host_id, "", Some("10.0.0.2")).await;
        let _ = next_mux(&mut host).await;

        // Verify client ping/pong keepalive.
        cb1.send(Message::Text("ping".to_string())).await.unwrap();
        assert_eq!(next_text(&mut cb1).await, "pong");

        // 4th pending client from IP-C arrives -> fair-IP eviction MUST evict ca1
        // (oldest from IP-A, which holds 2 pending sockets vs IP-B's 1)!
        let mut cc1 =
            connect_client_with_ip(relay.addr, &id.host_id, "", Some("10.0.0.3")).await;
        expect_close_code(&mut ca1, CLOSE_TIMEOUT).await;

        // Host receives CLOSE(open_a1_sid, 4408) and OPEN for cc1.
        let (close_ty, close_sid, close_payload) = next_mux(&mut host).await;
        assert_eq!(close_ty, MSG_CLOSE);
        assert_eq!(close_sid, open_a1_sid);
        assert_eq!(decode_close_code(&close_payload).unwrap(), CLOSE_TIMEOUT);
        let (open_c1_ty, _, _) = next_mux(&mut host).await;
        assert_eq!(open_c1_ty, MSG_OPEN);

        // Promote ca2 -> Active, then test `a:<n>` validation:
        // send 10 bytes, valid ack `a:10`, then non-monotonic `a:5` -> 4402!
        host.send(Message::Binary(encode_data(open_a2_sid, b"0123456789")))
            .await
            .unwrap();
        assert_eq!(next_binary(&mut ca2).await, b"0123456789");
        ca2.send(Message::Text("a:10".to_string())).await.unwrap();
        ca2.send(Message::Text("ping".to_string())).await.unwrap();
        assert_eq!(next_text(&mut ca2).await, "pong");

        // Non-monotonic ack -> 4402
        ca2.send(Message::Text("a:5".to_string())).await.unwrap();
        expect_close_code(&mut ca2, CLOSE_PROTOCOL_ERROR).await;
        let (cp_ty, cp_sid, cp_payload) = next_mux(&mut host).await;
        assert_eq!(cp_ty, MSG_CLOSE);
        assert_eq!(cp_sid, open_a2_sid);
        assert_eq!(
            decode_close_code(&cp_payload).unwrap(),
            CLOSE_PROTOCOL_ERROR
        );

        // Over-limit ack (`a:999` when 0 bytes sent to cc1) -> 4402
        cc1.send(Message::Text("a:999".to_string())).await.unwrap();
        expect_close_code(&mut cc1, CLOSE_PROTOCOL_ERROR).await;

        let _ = cb1.close(None).await;
        relay.stop().await;
    }

    #[tokio::test]
    async fn test_7_active_cap_backpressure_and_idle_reaper() {
        let relay = TestRelay::start(RelayConfig {
            max_active: 1,
            pending_timeout_ms: 5_000,
            idle_timeout_ms: 5_000,
            ..Default::default()
        })
        .await;
        let id = HostIdentity::generate();

        let mut host = connect_authenticated_host(relay.addr, &id, "", None).await;
        let mut c1 = connect_client_with_ip(relay.addr, &id.host_id, "", None).await;
        let (_, s1, _) = next_mux(&mut host).await;
        let mut c2 = connect_client_with_ip(relay.addr, &id.host_id, "", None).await;
        let (_, s2, _) = next_mux(&mut host).await;

        // Promote s1 -> Active (fills max_active = 1)
        host.send(Message::Binary(encode_data(s1, b"ok")))
            .await
            .unwrap();
        assert_eq!(next_binary(&mut c1).await, b"ok");

        // Attempting to promote s2 -> Active exceeds max_active -> 4429!
        host.send(Message::Binary(encode_data(s2, b"too-many")))
            .await
            .unwrap();
        expect_close_code(&mut c2, CLOSE_RATE_LIMITED).await;
        let (c2_ty, c2_sid, c2_payload) = next_mux(&mut host).await;
        assert_eq!(c2_ty, MSG_CLOSE);
        assert_eq!(c2_sid, s2);
        assert_eq!(decode_close_code(&c2_payload).unwrap(), CLOSE_RATE_LIMITED);

        // Exceed 4 MiB unacked on c1 -> 4408!
        let big = vec![0x7Au8; 1_000_000];
        for _ in 0..5 {
            host.send(Message::Binary(encode_data(s1, &big)))
                .await
                .unwrap();
        }
        // Drain up to 4 messages then expect 4408 close frame.
        let mut saw_4408 = false;
        for _ in 0..6 {
            match tokio::time::timeout(Duration::from_secs(2), c1.next())
                .await
                .unwrap()
            {
                Some(Ok(Message::Binary(_))) => continue,
                Some(Ok(Message::Close(Some(cf)))) => {
                    assert_eq!(u16::from(cf.code), CLOSE_TIMEOUT);
                    saw_4408 = true;
                    break;
                }
                other => panic!("unexpected msg during backpressure test: {other:?}"),
            }
        }
        assert!(saw_4408, "expected client to be closed with 4408 on >4 MiB unacked");

        relay.stop().await;

        // Idle timeout reaper test (short idle_timeout_ms = 180ms)
        let idle_relay = TestRelay::start(RelayConfig {
            idle_timeout_ms: 180,
            ..Default::default()
        })
        .await;
        let mut idle_host = connect_authenticated_host(idle_relay.addr, &id, "", None).await;
        expect_close_code(&mut idle_host, CLOSE_TIMEOUT).await;
        idle_relay.stop().await;
    }

    #[tokio::test]
    async fn test_8_public_origin_forwarded_proto_and_protocol_guards() {
        // 8a. --public-origin override
        let relay_po = TestRelay::start(RelayConfig {
            public_origin: Some("wss://relay.example.org".to_string()),
            ..Default::default()
        })
        .await;
        let id = HostIdentity::generate();

        let _host_po = connect_authenticated_host(
            relay_po.addr,
            &id,
            "",
            Some("wss://relay.example.org"),
        )
        .await;
        relay_po.stop().await;

        // 8b. X-Forwarded-Proto: https -> wss://<Host> when --trust-proxy-headers is enabled
        let relay = TestRelay::start(RelayConfig {
            trust_proxy_headers: true,
            ..Default::default()
        })
        .await;
        {
            let url = format!("ws://{}/v1/host/{}", relay.addr, id.host_id);
            let mut req = url.into_client_request().unwrap();
            req.headers_mut()
                .insert("x-forwarded-proto", HeaderValue::from_static("https"));
            let (mut ws, _) = connect_async(req).await.unwrap();
            let ch = next_binary(&mut ws).await;
            let mut arr = [0u8; 32];
            arr.copy_from_slice(&ch);
            let expected_origin = format!("wss://{}", relay.addr);
            ws.send(Message::Binary(id.sign_challenge(&expected_origin, &arr)))
                .await
                .unwrap();
            ws.send(Message::Text("ping".to_string())).await.unwrap();
            assert_eq!(next_text(&mut ws).await, "pong");
        }

        // 8c. PAIR_SLOT with non-Crockford first 3 bytes -> 4402
        {
            let mut host = connect_authenticated_host(relay.addr, &id, "", None).await;
            host.send(Message::Binary(encode_mux_frame(
                MSG_PAIR_SLOT,
                0,
                b"bad00000000000000000000000000000000",
            )))
            .await
            .unwrap();
            expect_close_code(&mut host, CLOSE_PROTOCOL_ERROR).await;
        }

        // 8d. CREDIT without ?credit=1 -> 4402
        {
            let mut host = connect_authenticated_host(relay.addr, &id, "", None).await;
            host.send(Message::Binary(encode_credit(1, 10)))
                .await
                .unwrap();
            expect_close_code(&mut host, CLOSE_PROTOCOL_ERROR).await;
        }

        // 8e. Over-crediting (CREDIT > forwarded_to_host) -> 4402
        {
            let mut host = connect_authenticated_host(relay.addr, &id, "credit=1", None).await;
            let mut client =
                connect_client_with_ip(relay.addr, &id.host_id, "credit=1", None).await;
            let (_, sid, _) = next_mux(&mut host).await;
            client.send(Message::Binary(b"12345".to_vec())).await.unwrap();
            let _ = next_mux(&mut host).await;
            host.send(Message::Binary(encode_credit(sid, 6)))
                .await
                .unwrap();
            expect_close_code(&mut host, CLOSE_PROTOCOL_ERROR).await;
            expect_close_code(&mut client, CLOSE_HOST_OFFLINE).await;
        }

        // 8f. Message > 1 MiB -> 1009
        {
            let mut host = connect_authenticated_host(relay.addr, &id, "", None).await;
            let oversized = vec![0x02u8; MAX_MESSAGE_BYTES + 1];
            host.send(Message::Binary(oversized)).await.unwrap();
            expect_close_code(&mut host, CLOSE_MESSAGE_TOO_BIG).await;
        }

        relay.stop().await;
    }

    #[tokio::test]
    async fn test_9_pair_session_budgets_charged_only_on_first_data() {
        let relay = TestRelay::start(RelayConfig {
            trust_proxy_headers: true,
            max_active: 32,
            max_pending: 16,
            ..Default::default()
        })
        .await;
        let id = HostIdentity::generate();

        let mut host = connect_authenticated_host(relay.addr, &id, "", None).await;
        let mut reg = Vec::new();
        reg.extend_from_slice(b"9P4");
        reg.extend_from_slice(&[0x33u8; 32]);
        host.send(Message::Binary(encode_mux_frame(MSG_PAIR_SLOT, 0, &reg)))
            .await
            .unwrap();
        let (_, _, ack) = next_mux(&mut host).await;
        assert_eq!(ack, vec![PAIR_STATUS_REGISTERED, b'9', b'P', b'4']);

        // 12 clients connect with `?pair=9P4` from distinct IPs and close BEFORE host sends DATA.
        // Slot session budget (10/10m) must NOT be charged!
        for i in 0..12 {
            let ip = format!("192.0.2.{}", i + 1);
            let mut c =
                connect_client_with_ip(relay.addr, &id.host_id, "pair=9P4", Some(&ip)).await;
            let (ty, _, payload) = next_mux(&mut host).await;
            assert_eq!(ty, MSG_OPEN);
            assert_eq!(payload, b"9P4");
            let _ = c.close(None).await;
            let (cty, _, _) = next_mux(&mut host).await;
            assert_eq!(cty, MSG_CLOSE);
        }

        // Now 10 clients connect from distinct IPs and host sends first DATA to each -> all 10 succeed!
        let mut active_clients = Vec::new();
        for i in 0..10 {
            let ip = format!("198.51.100.{}", i + 1);
            let mut c =
                connect_client_with_ip(relay.addr, &id.host_id, "pair=9P4", Some(&ip)).await;
            let (ty, sid, _) = next_mux(&mut host).await;
            assert_eq!(ty, MSG_OPEN);
            host.send(Message::Binary(encode_data(sid, b"hi")))
                .await
                .unwrap();
            assert_eq!(next_binary(&mut c).await, b"hi");
            active_clients.push(c);
        }

        // 11th client on same slot (even from fresh IP) exceeds 10/10m slot session budget -> 4429!
        let mut c11 =
            connect_client_with_ip(relay.addr, &id.host_id, "pair=9P4", Some("203.0.113.11"))
                .await;
        expect_close_code(&mut c11, CLOSE_RATE_LIMITED).await;

        // Register a second slot `9P5` and test per-IP session budget (3 per 10m -> 4th gets 4429).
        let mut reg2 = Vec::new();
        reg2.extend_from_slice(b"9P5");
        reg2.extend_from_slice(&[0x33u8; 32]);
        host.send(Message::Binary(encode_mux_frame(MSG_PAIR_SLOT, 0, &reg2)))
            .await
            .unwrap();
        let (_, _, ack2) = next_mux(&mut host).await;
        assert_eq!(ack2, vec![PAIR_STATUS_REGISTERED, b'9', b'P', b'5']);

        for _ in 0..3 {
            let mut c =
                connect_client_with_ip(relay.addr, &id.host_id, "pair=9P5", Some("203.0.113.77"))
                    .await;
            let (ty, _, _) = next_mux(&mut host).await;
            assert_eq!(ty, MSG_OPEN);
            let _ = c.close(None).await;
            let (cty, _, _) = next_mux(&mut host).await;
            assert_eq!(cty, MSG_CLOSE);
        }
        let mut c_ip_4 =
            connect_client_with_ip(relay.addr, &id.host_id, "pair=9P5", Some("203.0.113.77"))
                .await;
        expect_close_code(&mut c_ip_4, CLOSE_RATE_LIMITED).await;

        drop(active_clients);
        relay.stop().await;
    }

    #[tokio::test]
    async fn test_10_pending_timeout_atomic_batch_and_host_ack() {
        let relay = TestRelay::start(RelayConfig {
            pending_timeout_ms: 160,
            idle_timeout_ms: 5_000,
            ..Default::default()
        })
        .await;
        let id = HostIdentity::generate();

        let mut host = connect_authenticated_host(relay.addr, &id, "batch=1", None).await;

        // 10a. Pending client never receives host DATA -> reaped with 4408 & host gets CLOSE(4408).
        let mut pending_c = connect_client_with_ip(relay.addr, &id.host_id, "", None).await;
        let (ty, psid, _) = next_mux(&mut host).await;
        assert_eq!(ty, MSG_OPEN);
        expect_close_code(&mut pending_c, CLOSE_TIMEOUT).await;
        let (cty, csid, cpayload) = next_mux(&mut host).await;
        assert_eq!(cty, MSG_CLOSE);
        assert_eq!(csid, psid);
        assert_eq!(decode_close_code(&cpayload).unwrap(), CLOSE_TIMEOUT);

        // 10b. Host ack `a:<n>` valid (OPEN=5B + CLOSE=7B = 12B), then atomic batch rejection.
        host.send(Message::Text("a:12".to_string())).await.unwrap();
        host.send(Message::Text("ping".to_string())).await.unwrap();
        assert_eq!(next_text(&mut host).await, "pong");

        let mut c2 = connect_client_with_ip(relay.addr, &id.host_id, "", None).await;
        let (_, sid2, _) = next_mux(&mut host).await;
        // Batch has a valid DATA frame followed by an invalid CLOSE frame (1-byte payload).
        // Because all frames are validated BEFORE executing any, c2 MUST NOT receive the DATA!
        let bad_batch = encode_batch(&[
            encode_data(sid2, b"must-not-be-delivered"),
            encode_mux_frame(MSG_CLOSE, sid2, &[0x01]),
        ]);
        host.send(Message::Binary(bad_batch)).await.unwrap();
        expect_close_code(&mut host, CLOSE_PROTOCOL_ERROR).await;
        // c2 receives 4404 directly (NOT the DATA message!).
        expect_close_code(&mut c2, CLOSE_HOST_OFFLINE).await;

        // 10c. Host invalid `a:999` exceeding sent bytes -> 4402.
        let mut host2 = connect_authenticated_host(relay.addr, &id, "", None).await;
        host2.send(Message::Text("a:999".to_string())).await.unwrap();
        expect_close_code(&mut host2, CLOSE_PROTOCOL_ERROR).await;

        relay.stop().await;
    }

    #[tokio::test]
    async fn test_11_proxy_headers_ignored_by_default_and_security_bounds() {
        // 11a. Default config ignores spoofed Host / X-Forwarded-Proto (prevents origin reflection)
        // and ignores spoofed CF-Connecting-IP / X-Forwarded-For (prevents rate-limit bypass).
        let relay = TestRelay::start(RelayConfig::default()).await;
        let id = HostIdentity::generate();

        // Spoofed Host + X-Forwarded-Proto signed for attacker origin -> 4403 Unauthorized!
        {
            let url = format!("ws://{}/v1/host/{}", relay.addr, id.host_id);
            let mut req = url.into_client_request().unwrap();
            req.headers_mut()
                .insert("host", HeaderValue::from_static("evil-relay.example"));
            req.headers_mut()
                .insert("x-forwarded-proto", HeaderValue::from_static("https"));
            let (mut ws, _) = connect_async(req).await.unwrap();
            let ch = next_binary(&mut ws).await;
            let mut arr = [0u8; 32];
            arr.copy_from_slice(&ch);
            ws.send(Message::Binary(
                id.sign_challenge("wss://evil-relay.example", &arr),
            ))
            .await
            .unwrap();
            expect_close_code(&mut ws, CLOSE_UNAUTHORIZED).await;
        }

        // Authentic host binds slot `2K4`, then 4 lookups with 4 DIFFERENT spoofed CF-Connecting-IP
        // headers still share loopback peer_addr -> 4th MUST hit 429!
        let mut host = connect_authenticated_host(relay.addr, &id, "", None).await;
        let mut reg = Vec::new();
        reg.extend_from_slice(b"2K4");
        reg.extend_from_slice(&[0x55u8; 32]);
        host.send(Message::Binary(encode_mux_frame(MSG_PAIR_SLOT, 0, &reg)))
            .await
            .unwrap();
        let (_, _, ack) = next_mux(&mut host).await;
        assert_eq!(ack, vec![PAIR_STATUS_REGISTERED, b'2', b'K', b'4']);

        for i in 1..=3 {
            let spoof = format!("198.51.100.{i}");
            let (s, _, _) = http_raw(
                relay.addr,
                "GET",
                "/v1/pair/2K4",
                &[("cf-connecting-ip", &spoof)],
            )
            .await;
            assert_eq!(s, 200);
        }
        let (rl, _, _) = http_raw(
            relay.addr,
            "GET",
            "/v1/pair/2K4",
            &[("cf-connecting-ip", "203.0.113.200")],
        )
        .await;
        assert_eq!(rl, 429, "spoofed CF-Connecting-IP must not bypass per-IP limit");

        relay.stop().await;

        // 11b. Trusted proxy IP parsing uses canonical IpAddr & rightmost XFF entry, rejecting garbage.
        let peer: SocketAddr = "127.0.0.1:40000".parse().unwrap();
        let mut hdrs = HashMap::new();
        hdrs.insert(
            "x-forwarded-for".to_string(),
            "198.51.100.9, 203.0.113.42".to_string(),
        );
        assert_eq!(extract_client_ip(&hdrs, peer, true), "203.0.113.42");
        assert_eq!(extract_client_ip(&hdrs, peer, false), "127.0.0.1");

        let mut bad_hdrs = HashMap::new();
        bad_hdrs.insert(
            "cf-connecting-ip".to_string(),
            "not-an-ip-".repeat(200),
        );
        assert_eq!(extract_client_ip(&bad_hdrs, peer, true), "127.0.0.1");

        // 11c. Non-loopback bind without --public-origin or --trust-proxy-headers is rejected.
        let non_loopback_err = RelayServer::bind(RelayConfig {
            host: "0.0.0.0".to_string(),
            port: 0,
            public_origin: None,
            trust_proxy_headers: false,
            ..Default::default()
        })
        .await;
        assert!(non_loopback_err.is_err());

        // 11d. RateLimiter enforces MAX_RATE_LIMITER_BUCKETS upper bound.
        let mut rl = RateLimiter::default();
        let now = Instant::now();
        for i in 0..(MAX_RATE_LIMITER_BUCKETS + 128) {
            rl.record(&format!("k-{i}"), RATE_LIMIT_WINDOW, now);
        }
        assert!(rl.buckets.len() <= MAX_RATE_LIMITER_BUCKETS);
    }
}
