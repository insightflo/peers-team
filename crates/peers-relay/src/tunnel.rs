//! Zero-VPN Blind E2EE tunnel engine over `peers-relay` (Doriterm v1.13 wire contract).
//!
//! Cryptographic design (100% `ring` constant-time primitives, zero extra crates):
//! - Host persistent `Ed25519` identity (`HostKeypair`, persisted `0600`) derives `hostId`
//!   via `wire::host_id_of(sign_pub)` and signs both the Doriterm uplink challenge and every
//!   client session's ephemeral X25519 handshake transcript.
//! - Each client request establishes fresh mutual ephemeral `X25519` keys (Full Forward Secrecy),
//!   verifies the host's `Ed25519` signature against the client-pinned `sign_pub` BEFORE sending
//!   any HTTP request or Bearer token (defeats active MitM relays), derives directional
//!   `ChaCha20-Poly1305` keys via `HKDF-SHA256`, and exchanges structured JSON HTTP envelopes
//!   (eliminating raw HTTP/1.1 request smuggling).

use crate::wire::{
    base64url_encode, build_host_auth_message, decode_mux_frame, encode_close, encode_data,
    host_id_of, is_valid_host_id, AUTH_CHALLENGE_LEN, CLOSE_NORMAL, CLOSE_PROTOCOL_ERROR,
    CLOSE_TIMEOUT, CLOSE_UNAUTHORIZED, CREDIT_STEP_BYTES, MAX_MESSAGE_BYTES, MSG_CLOSE, MSG_DATA,
    MSG_OPEN,
};
use peers_relay_invariants::{
    is_valid_tunnel_frame, next_aead_nonce, sealed_tunnel_frame_len, KIND_CLIENT_HELLO,
    KIND_ENC_REQUEST, KIND_ENC_RESPONSE, KIND_HOST_HELLO, STAGE_CLIENT_HELLO, STAGE_ENC_REQUEST,
    STAGE_ENC_RESPONSE, STAGE_HOST_HELLO,
};
use futures_util::{SinkExt, StreamExt};
use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, CHACHA20_POLY1305};
use ring::agreement::{self, EphemeralPrivateKey, UnparsedPublicKey as AgreementPubKey, X25519};
use ring::digest;
use ring::hkdf;
use ring::rand::SystemRandom;
use ring::signature::{Ed25519KeyPair, KeyPair, UnparsedPublicKey as SigPubKey, ED25519};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::{mpsc, watch, Semaphore};
use tokio_tungstenite::connect_async_with_config;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::tungstenite::Message;

const E2EE_HOST_SIG_DOMAIN: &[u8] = b"peers-e2ee-v1-host";
const E2EE_SALT_DOMAIN: &[u8] = b"peers-e2ee-v1-salt";
const E2EE_INFO_C2H: &[u8] = b"peers-e2ee-v1-c2h";
const E2EE_INFO_H2C: &[u8] = b"peers-e2ee-v1-h2c";
const E2EE_AAD_REQ: &[u8] = b"peers-e2ee-v1-req";
const E2EE_AAD_RES: &[u8] = b"peers-e2ee-v1-res";

const MAX_LOCAL_RESPONSE_BYTES: usize = 900 * 1024;
const MAX_WS_FRAME_BYTES: usize = MAX_MESSAGE_BYTES + 4096;
const MAX_CONCURRENT_SESSIONS: usize = 64;
const MAX_TUNNEL_HEADERS: usize = 16;
const HALF_OPEN_SESSION_TIMEOUT: Duration = Duration::from_secs(15);
const WAKE_JUMP_THRESHOLD_SECS: u64 = 10;

fn tunnel_ws_config() -> WebSocketConfig {
    WebSocketConfig {
        max_message_size: Some(MAX_WS_FRAME_BYTES),
        max_frame_size: Some(MAX_WS_FRAME_BYTES),
        ..Default::default()
    }
}

/// Decode RFC 4648 base64url without padding.
pub fn base64url_decode(input: &str) -> Result<Vec<u8>, String> {
    let bytes = input.trim().as_bytes();
    if bytes.is_empty() {
        return Ok(Vec::new());
    }
    if bytes.len() % 4 == 1 {
        return Err("invalid base64url length".to_string());
    }
    let mut out = Vec::with_capacity((bytes.len() * 3) / 4);
    let mut buf: u32 = 0;
    let mut bits: u32 = 0;
    for &b in bytes {
        let val: u32 = match b {
            b'A'..=b'Z' => (b - b'A') as u32,
            b'a'..=b'z' => (b - b'a' + 26) as u32,
            b'0'..=b'9' => (b - b'0' + 52) as u32,
            b'-' => 62,
            b'_' => 63,
            _ => return Err(format!("invalid base64url character: {}", b as char)),
        };
        buf = (buf << 6) | val;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xff) as u8);
        }
    }
    if bits > 0 {
        let mask = (1u32 << bits) - 1;
        if (buf & mask) != 0 {
            return Err("non-zero trailing bits in base64url".to_string());
        }
    }
    Ok(out)
}

/// Normalize a relay base URL into a canonical WebSocket origin (`ws://host[:port]` or `wss://host[:port]`).
pub fn normalize_relay_origin(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() || trimmed.len() > 256 {
        return Err("relay URL must be non-empty (<= 256 chars)".to_string());
    }
    let (scheme, rest) = if let Some(r) = trimmed.strip_prefix("wss://") {
        ("wss://", r)
    } else if let Some(r) = trimmed.strip_prefix("ws://") {
        ("ws://", r)
    } else if let Some(r) = trimmed.strip_prefix("https://") {
        ("wss://", r)
    } else if let Some(r) = trimmed.strip_prefix("http://") {
        ("ws://", r)
    } else {
        return Err("relay URL must start with ws://, wss://, http://, or https://".to_string());
    };
    let authority = rest.split('/').next().unwrap_or("");
    if authority.is_empty() {
        return Err("relay URL missing host".to_string());
    }
    if !authority
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b':' | b'[' | b']'))
    {
        return Err("relay URL host contains disallowed characters".to_string());
    }
    Ok(format!("{scheme}{authority}"))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PersistedHostKey {
    pkcs8_b64: String,
    sign_pub_b64: String,
    host_id: String,
}

/// Persistent `Ed25519` host identity for Doriterm v1.13 uplink auth and E2EE handshake signing.
#[derive(Clone)]
pub struct HostKeypair {
    pkcs8: Vec<u8>,
    sign_pub: [u8; 32],
    host_id: String,
}

impl HostKeypair {
    /// Generate a fresh Ed25519 host identity.
    pub fn generate() -> Result<Self, String> {
        let rng = SystemRandom::new();
        let doc = Ed25519KeyPair::generate_pkcs8(&rng)
            .map_err(|_| "failed to generate Ed25519 keypair".to_string())?;
        Self::from_pkcs8(doc.as_ref())
    }

    /// Reconstruct from PKCS#8 bytes.
    pub fn from_pkcs8(pkcs8: &[u8]) -> Result<Self, String> {
        let kp = Ed25519KeyPair::from_pkcs8(pkcs8)
            .map_err(|_| "invalid Ed25519 PKCS#8 keypair".to_string())?;
        let mut sign_pub = [0u8; 32];
        sign_pub.copy_from_slice(kp.public_key().as_ref());
        let host_id = host_id_of(&sign_pub);
        Ok(Self {
            pkcs8: pkcs8.to_vec(),
            sign_pub,
            host_id,
        })
    }

    /// Load an existing keypair from `path`, or atomically create a `0600` keypair file if missing.
    pub fn load_or_create(path: &Path) -> Result<Self, String> {
        if path.exists() {
            let raw = fs::read_to_string(path)
                .map_err(|e| format!("failed to read relay key {}: {e}", path.display()))?;
            let persisted: PersistedHostKey = serde_json::from_str(&raw)
                .map_err(|e| format!("invalid relay key JSON {}: {e}", path.display()))?;
            let pkcs8 = base64url_decode(&persisted.pkcs8_b64)?;
            let kp = Self::from_pkcs8(&pkcs8)?;
            if kp.host_id != persisted.host_id {
                return Err("persisted host_id does not match Ed25519 public key".to_string());
            }
            return Ok(kp);
        }

        let kp = Self::generate()?;
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)
                    .map_err(|e| format!("failed to create key dir {}: {e}", parent.display()))?;
            }
        }
        let persisted = PersistedHostKey {
            pkcs8_b64: base64url_encode(&kp.pkcs8),
            sign_pub_b64: base64url_encode(&kp.sign_pub),
            host_id: kp.host_id.clone(),
        };
        let serialized = serde_json::to_string_pretty(&persisted)
            .map_err(|e| format!("failed to serialize keypair: {e}"))?;
        let tmp = path.with_extension("json.tmp");
        #[cfg(unix)]
        {
            use std::io::Write;
            use std::os::unix::fs::OpenOptionsExt;
            let mut file = fs::OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(true)
                .mode(0o600)
                .open(&tmp)
                .map_err(|e| format!("failed to create {}: {e}", tmp.display()))?;
            file.write_all(serialized.as_bytes())
                .map_err(|e| format!("failed to write {}: {e}", tmp.display()))?;
            let _ = file.sync_all();
        }
        #[cfg(not(unix))]
        {
            fs::write(&tmp, serialized.as_bytes())
                .map_err(|e| format!("failed to write {}: {e}", tmp.display()))?;
        }
        fs::rename(&tmp, path)
            .map_err(|e| format!("failed to persist relay key {}: {e}", path.display()))?;
        Ok(kp)
    }

    pub fn host_id(&self) -> &str {
        &self.host_id
    }

    pub fn sign_pub(&self) -> &[u8; 32] {
        &self.sign_pub
    }

    pub fn sign_pub_b64(&self) -> String {
        base64url_encode(&self.sign_pub)
    }

    fn keypair(&self) -> Result<Ed25519KeyPair, String> {
        Ed25519KeyPair::from_pkcs8(&self.pkcs8)
            .map_err(|_| "failed to load Ed25519 signing key".to_string())
    }

    /// Build the 96-byte Doriterm v1.13 uplink auth reply: `signPub(32) || ed25519_sig(64)`.
    pub fn sign_uplink_challenge(
        &self,
        relay_origin: &str,
        challenge: &[u8; AUTH_CHALLENGE_LEN],
    ) -> Result<Vec<u8>, String> {
        let msg = build_host_auth_message(relay_origin, &self.host_id, challenge);
        let sig = self.keypair()?.sign(&msg);
        let mut reply = Vec::with_capacity(96);
        reply.extend_from_slice(&self.sign_pub);
        reply.extend_from_slice(sig.as_ref());
        Ok(reply)
    }

    /// Sign the E2EE session handshake transcript `(host_id || client_ephem_pub || host_ephem_pub)`.
    pub fn sign_e2ee_transcript(
        &self,
        client_pub: &[u8; 32],
        host_pub: &[u8; 32],
    ) -> Result<[u8; 64], String> {
        let transcript = build_e2ee_sig_input(&self.host_id, client_pub, host_pub);
        let sig = self.keypair()?.sign(&transcript);
        let mut out = [0u8; 64];
        out.copy_from_slice(sig.as_ref());
        Ok(out)
    }
}

fn build_e2ee_sig_input(host_id: &str, client_pub: &[u8; 32], host_pub: &[u8; 32]) -> Vec<u8> {
    let mut msg = Vec::with_capacity(E2EE_HOST_SIG_DOMAIN.len() + host_id.len() + 64);
    msg.extend_from_slice(E2EE_HOST_SIG_DOMAIN);
    msg.extend_from_slice(host_id.as_bytes());
    msg.extend_from_slice(client_pub);
    msg.extend_from_slice(host_pub);
    msg
}

fn build_aad(domain: &[u8], host_id: &str, client_pub: &[u8; 32], host_pub: &[u8; 32]) -> Vec<u8> {
    let mut aad = Vec::with_capacity(domain.len() + host_id.len() + 64);
    aad.extend_from_slice(domain);
    aad.extend_from_slice(host_id.as_bytes());
    aad.extend_from_slice(client_pub);
    aad.extend_from_slice(host_pub);
    aad
}

struct Key32;

impl hkdf::KeyType for Key32 {
    fn len(&self) -> usize {
        32
    }
}

fn derive_session_keys(
    shared_secret: &[u8],
    host_id: &str,
    client_pub: &[u8; 32],
    host_pub: &[u8; 32],
) -> Result<(LessSafeKey, LessSafeKey), String> {
    let mut salt_in = Vec::with_capacity(E2EE_SALT_DOMAIN.len() + host_id.len() + 64);
    salt_in.extend_from_slice(E2EE_SALT_DOMAIN);
    salt_in.extend_from_slice(host_id.as_bytes());
    salt_in.extend_from_slice(client_pub);
    salt_in.extend_from_slice(host_pub);
    let salt_digest = digest::digest(&digest::SHA256, &salt_in);

    let prk = hkdf::Salt::new(hkdf::HKDF_SHA256, salt_digest.as_ref()).extract(shared_secret);

    let mut c2h_bytes = [0u8; 32];
    prk.expand(&[E2EE_INFO_C2H], Key32)
        .map_err(|_| "HKDF expand c2h failed".to_string())?
        .fill(&mut c2h_bytes)
        .map_err(|_| "HKDF fill c2h failed".to_string())?;

    let mut h2c_bytes = [0u8; 32];
    prk.expand(&[E2EE_INFO_H2C], Key32)
        .map_err(|_| "HKDF expand h2c failed".to_string())?
        .fill(&mut h2c_bytes)
        .map_err(|_| "HKDF fill h2c failed".to_string())?;

    let k_c2h = LessSafeKey::new(
        UnboundKey::new(&CHACHA20_POLY1305, &c2h_bytes)
            .map_err(|_| "invalid c2h AEAD key".to_string())?,
    );
    let k_h2c = LessSafeKey::new(
        UnboundKey::new(&CHACHA20_POLY1305, &h2c_bytes)
            .map_err(|_| "invalid h2c AEAD key".to_string())?,
    );
    Ok((k_c2h, k_h2c))
}

fn checked_next_nonce_counter(counter: u64) -> Result<u64, String> {
    let next = next_aead_nonce(counter);
    if next == counter {
        Err("AEAD nonce counter exhausted; rekey required".to_string())
    } else {
        Ok(next)
    }
}

fn make_nonce(counter: u64) -> Nonce {
    let mut bytes = [0u8; 12];
    bytes[4..12].copy_from_slice(&counter.to_be_bytes());
    Nonce::assume_unique_for_key(bytes)
}

fn aead_seal(
    key: &LessSafeKey,
    counter: u64,
    aad: &[u8],
    plaintext: &[u8],
) -> Result<Vec<u8>, String> {
    let _ = checked_next_nonce_counter(counter)?;
    if sealed_tunnel_frame_len(plaintext.len() as u64) == 0 {
        return Err(format!(
            "tunnel payload too large: {} bytes",
            plaintext.len()
        ));
    }
    let mut buf = plaintext.to_vec();
    key.seal_in_place_append_tag(make_nonce(counter), Aad::from(aad), &mut buf)
        .map_err(|_| "AEAD encryption failed".to_string())?;
    Ok(buf)
}

fn aead_open(
    key: &LessSafeKey,
    counter: u64,
    aad: &[u8],
    ciphertext: &[u8],
) -> Result<Vec<u8>, String> {
    let _ = checked_next_nonce_counter(counter)?;
    let mut buf = ciphertext.to_vec();
    let plain = key
        .open_in_place(make_nonce(counter), Aad::from(aad), &mut buf)
        .map_err(|_| "AEAD decryption/authentication failed".to_string())?;
    Ok(plain.to_vec())
}

/// Structured HTTP/1.1 request envelope carried strictly inside ChaCha20-Poly1305 ciphertext.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TunnelHttpRequest {
    pub method: String,
    pub path: String,
    #[serde(default)]
    pub headers: Vec<(String, String)>,
    #[serde(default)]
    pub body: String,
}

/// Structured HTTP/1.1 response envelope carried strictly inside ChaCha20-Poly1305 ciphertext.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TunnelHttpResponse {
    pub status: u16,
    #[serde(default)]
    pub body: String,
}

/// Validate a decrypted tunnel HTTP request before forwarding to loopback `teamd`.
/// Prevents request smuggling, query-string/duplicate-header bypasses, and unauthenticated
/// remote takeover on `AuthMode::None` loopback `teamd` instances.
fn validate_tunnel_http_request(req: &TunnelHttpRequest) -> Result<(), String> {
    let allowed_route = matches!(
        (req.method.as_str(), req.path.as_str()),
        ("GET", "/health")
            | ("POST", "/heartbeat")
            | ("POST", "/evidence")
            | ("POST", "/mcp")
    );
    if !allowed_route {
        return Err(format!(
            "disallowed tunnel HTTP route: {} {}",
            req.method, req.path
        ));
    }
    if req.headers.len() > MAX_TUNNEL_HEADERS {
        return Err("too many tunnel HTTP headers".to_string());
    }

    let mut seen_headers: HashSet<String> = HashSet::with_capacity(req.headers.len());
    let mut has_bearer = false;
    let mut has_device_hdr = false;
    for (k, v) in &req.headers {
        if k.is_empty()
            || k.len() > 128
            || v.len() > 4096
            || k.bytes().any(|b| b <= 0x20 || b == 0x7f || b == b':')
            || v.bytes().any(|b| b < 0x20 || b == 0x7f)
        {
            return Err("invalid tunnel HTTP header".to_string());
        }
        let lower = k.to_ascii_lowercase();
        if !is_allowed_forward_header(&lower) {
            return Err(format!("disallowed tunnel HTTP header: {k}"));
        }
        if !seen_headers.insert(lower.clone()) {
            return Err(format!("duplicate tunnel HTTP header: {k}"));
        }
        if lower == "authorization" {
            let trimmed = v.trim();
            let Some((scheme, token)) = trimmed.split_once(char::is_whitespace) else {
                return Err("tunnel Authorization header must use Bearer scheme".to_string());
            };
            if !scheme.eq_ignore_ascii_case("bearer") || token.trim().is_empty() {
                return Err("tunnel Authorization header must carry non-empty Bearer token".to_string());
            }
            has_bearer = true;
        } else if lower == "x-device-token" {
            if v.trim().is_empty() {
                return Err("tunnel X-Device-Token header must not be empty".to_string());
            }
            has_device_hdr = true;
        }
    }
    if has_bearer && has_device_hdr {
        return Err("ambiguous tunnel auth headers: provide Authorization or X-Device-Token, not both".to_string());
    }
    if req.path != "/health" && !has_bearer && !has_device_hdr {
        return Err(format!(
            "tunnel {} requires device Bearer or X-Device-Token credential",
            req.path
        ));
    }
    Ok(())
}

fn is_allowed_forward_header(lower_name: &str) -> bool {
    matches!(
        lower_name,
        "authorization" | "content-type" | "accept" | "mcp-session-id" | "x-device-token"
    )
}

async fn forward_to_local_teamd(
    local_addr: SocketAddr,
    req: &TunnelHttpRequest,
) -> Result<TunnelHttpResponse, String> {
    validate_tunnel_http_request(req)?;
    let mut stream = tokio::time::timeout(Duration::from_secs(10), TcpStream::connect(local_addr))
        .await
        .map_err(|_| "local teamd connect timeout".to_string())?
        .map_err(|e| format!("local teamd connect error: {e}"))?;

    let body_bytes = req.body.as_bytes();
    let mut raw_req = format!(
        "{} {} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\nContent-Length: {}\r\n",
        req.method,
        req.path,
        local_addr,
        body_bytes.len()
    );
    for (k, v) in &req.headers {
        if is_allowed_forward_header(&k.to_ascii_lowercase()) {
            raw_req.push_str(&format!("{k}: {v}\r\n"));
        }
    }
    raw_req.push_str("\r\n");
    let mut wire_req = raw_req.into_bytes();
    wire_req.extend_from_slice(body_bytes);

    stream
        .write_all(&wire_req)
        .await
        .map_err(|e| format!("local write failed: {e}"))?;
    let _ = stream.flush().await;

    let mut resp_buf = Vec::new();
    let mut chunk = [0u8; 8192];
    let read_fut = async {
        loop {
            let n = stream
                .read(&mut chunk)
                .await
                .map_err(|e| format!("local read failed: {e}"))?;
            if n == 0 {
                break;
            }
            if resp_buf.len() + n > MAX_LOCAL_RESPONSE_BYTES {
                return Err("local teamd response exceeded tunnel size cap".to_string());
            }
            resp_buf.extend_from_slice(&chunk[..n]);
        }
        Ok::<(), String>(())
    };
    tokio::time::timeout(Duration::from_secs(20), read_fut)
        .await
        .map_err(|_| "local teamd response timeout".to_string())??;

    let Some(hdr_end) = resp_buf.windows(4).position(|w| w == b"\r\n\r\n") else {
        return Err("malformed HTTP response from local teamd".to_string());
    };
    let head = String::from_utf8_lossy(&resp_buf[..hdr_end]);
    let status_line = head.lines().next().unwrap_or("");
    let status = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or_else(|| format!("invalid HTTP status line: {status_line}"))?;
    let body = String::from_utf8_lossy(&resp_buf[hdr_end + 4..]).into_owned();
    Ok(TunnelHttpResponse { status, body })
}

// ---------------------------------------------------------------------------
// Host Uplink Bridge (embedded in `teamd`)
// ---------------------------------------------------------------------------

/// Read-only live status handle for the embedded `teamd` relay uplink.
#[derive(Clone)]
pub struct HostUplinkStatus {
    pub relay_url: String,
    pub host_id: String,
    pub sign_pub: String,
    connected: Arc<AtomicBool>,
}

impl HostUplinkStatus {
    pub fn is_connected(&self) -> bool {
        self.connected.load(Ordering::SeqCst)
    }

    pub fn as_json(&self) -> serde_json::Value {
        serde_json::json!({
            "enabled": true,
            "relay_url": self.relay_url,
            "host_id": self.host_id,
            "sign_pub": self.sign_pub,
            "connected": self.is_connected(),
        })
    }
}

/// Running background host uplink bridge connecting local `teamd` outbound to `peers-relay`.
pub struct HostUplinkHandle {
    status: HostUplinkStatus,
    stop: Arc<AtomicBool>,
    stop_tx: watch::Sender<bool>,
    thread: Option<JoinHandle<()>>,
}

impl HostUplinkHandle {
    /// Start an outbound E2EE host uplink connecting `local_teamd_addr` to `relay_url`.
    pub fn start(
        relay_url: &str,
        key_path: Option<&Path>,
        local_teamd_addr: SocketAddr,
    ) -> Result<Self, String> {
        let relay_origin = normalize_relay_origin(relay_url)?;
        let keypair = match key_path {
            Some(p) => HostKeypair::load_or_create(p)?,
            None => HostKeypair::generate()?,
        };
        Self::start_with_keypair(&relay_origin, keypair, local_teamd_addr)
    }

    /// Start with an explicit [`HostKeypair`] (useful for tests or custom key stores).
    pub fn start_with_keypair(
        relay_url: &str,
        keypair: HostKeypair,
        local_teamd_addr: SocketAddr,
    ) -> Result<Self, String> {
        let relay_origin = normalize_relay_origin(relay_url)?;
        let connected = Arc::new(AtomicBool::new(false));
        let stop = Arc::new(AtomicBool::new(false));
        let (stop_tx, stop_rx) = watch::channel(false);

        let status = HostUplinkStatus {
            relay_url: relay_origin.clone(),
            host_id: keypair.host_id().to_string(),
            sign_pub: keypair.sign_pub_b64(),
            connected: Arc::clone(&connected),
        };

        let stop_bg = Arc::clone(&stop);
        let thread = thread::Builder::new()
            .name("peers-relay-uplink".to_string())
            .spawn(move || {
                let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                else {
                    return;
                };
                rt.block_on(run_uplink_loop(
                    relay_origin,
                    keypair,
                    local_teamd_addr,
                    connected,
                    stop_bg,
                    stop_rx,
                ));
            })
            .map_err(|e| format!("failed to spawn relay uplink thread: {e}"))?;

        Ok(Self {
            status,
            stop,
            stop_tx,
            thread: Some(thread),
        })
    }

    pub fn status(&self) -> HostUplinkStatus {
        self.status.clone()
    }

    pub fn shutdown(mut self) {
        self.stop_inner();
    }

    fn stop_inner(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = self.stop_tx.send(true);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for HostUplinkHandle {
    fn drop(&mut self) {
        self.stop_inner();
    }
}

struct EstablishedSession {
    k_c2h: LessSafeKey,
    k_h2c: LessSafeKey,
    client_pub: [u8; 32],
    host_pub: [u8; 32],
}

struct TrackedSession {
    created_at: Instant,
    state: HostSessionState,
}

enum HostSessionState {
    AwaitingHello,
    Established(Box<EstablishedSession>),
}

fn wake_jump_detected(prev_wall: SystemTime, prev_mono: Instant) -> bool {
    let now_wall = SystemTime::now();
    let now_mono = Instant::now();
    let mono_dt = now_mono.saturating_duration_since(prev_mono).as_secs();
    let wall_dt = now_wall
        .duration_since(prev_wall)
        .map(|d| d.as_secs())
        .unwrap_or(WAKE_JUMP_THRESHOLD_SECS + 1);
    let skew = wall_dt.abs_diff(mono_dt);
    mono_dt > WAKE_JUMP_THRESHOLD_SECS
        || wall_dt > WAKE_JUMP_THRESHOLD_SECS
        || skew > WAKE_JUMP_THRESHOLD_SECS
}

async fn run_uplink_loop(
    relay_origin: String,
    keypair: HostKeypair,
    local_teamd_addr: SocketAddr,
    connected: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    mut stop_rx: watch::Receiver<bool>,
) {
    let mut backoff_sec = 1u64;
    while !stop.load(Ordering::SeqCst) {
        let started = Instant::now();
        let res = run_single_uplink(
            &relay_origin,
            &keypair,
            local_teamd_addr,
            &connected,
            &mut stop_rx,
        )
        .await;
        connected.store(false, Ordering::SeqCst);

        if stop.load(Ordering::SeqCst) || *stop_rx.borrow() {
            break;
        }
        // Reset backoff immediately after a wake-jump or a session that stayed up >= 15s.
        if matches!(res, Ok(true)) || started.elapsed() >= Duration::from_secs(15) {
            backoff_sec = 1;
        }
        let sleep_dur = Duration::from_secs(backoff_sec);
        backoff_sec = (backoff_sec * 2).min(30);
        tokio::select! {
            _ = tokio::time::sleep(sleep_dur) => {}
            _ = stop_rx.changed() => {
                if *stop_rx.borrow() {
                    break;
                }
            }
        }
    }
}

/// Seal a tunnel response envelope, falling back to a compact encrypted 502 if JSON expansion
/// exceeds `MAX_TUNNEL_PLAINTEXT_BYTES`.
fn seal_tunnel_response_frame(
    sid: u32,
    k_h2c: &LessSafeKey,
    res_aad: &[u8],
    resp: &TunnelHttpResponse,
) -> Option<Vec<u8>> {
    let resp_plain = serde_json::to_vec(resp).unwrap_or_default();
    let ct = match aead_seal(k_h2c, 0, res_aad, &resp_plain) {
        Ok(ct) => ct,
        Err(_) => {
            let fallback = TunnelHttpResponse {
                status: 502,
                body: r#"{"error":"tunnel response exceeded AEAD payload limit"}"#.to_string(),
            };
            let fallback_plain = serde_json::to_vec(&fallback).unwrap_or_default();
            aead_seal(k_h2c, 0, res_aad, &fallback_plain).ok()?
        }
    };
    let mut msg4 = Vec::with_capacity(1 + ct.len());
    msg4.push(KIND_ENC_RESPONSE);
    msg4.extend_from_slice(&ct);
    Some(encode_data(sid, &msg4))
}

#[allow(clippy::too_many_arguments)]
fn handle_uplink_binary_frame(
    raw: &[u8],
    keypair: &HostKeypair,
    local_teamd_addr: SocketAddr,
    sessions: &mut HashMap<u32, TrackedSession>,
    inflight_sem: &Arc<Semaphore>,
    out_tx: &mpsc::Sender<Vec<Vec<u8>>>,
    immediate_out: &mut Vec<Vec<u8>>,
) -> bool {
    let Ok(frame) = decode_mux_frame(raw) else {
        return false;
    };
    let mut should_ack_now = false;
    match frame.msg_type {
        MSG_OPEN => {
            let inflight = MAX_CONCURRENT_SESSIONS.saturating_sub(inflight_sem.available_permits());
            if sessions.len().saturating_add(inflight) < MAX_CONCURRENT_SESSIONS {
                sessions.insert(
                    frame.sid,
                    TrackedSession {
                        created_at: Instant::now(),
                        state: HostSessionState::AwaitingHello,
                    },
                );
            } else {
                immediate_out.push(encode_close(frame.sid, CLOSE_PROTOCOL_ERROR));
                should_ack_now = true;
            }
        }
        MSG_CLOSE => {
            sessions.remove(&frame.sid);
            should_ack_now = true;
        }
        MSG_DATA => {
            let sid = frame.sid;
            let payload = frame.payload;
            let Some(tracked) = sessions.remove(&sid) else {
                immediate_out.push(encode_close(sid, CLOSE_PROTOCOL_ERROR));
                return true;
            };
            match tracked.state {
                HostSessionState::AwaitingHello => {
                    if payload.is_empty()
                        || !is_valid_tunnel_frame(
                            STAGE_CLIENT_HELLO,
                            payload[0],
                            payload.len() as u64,
                        )
                    {
                        immediate_out.push(encode_close(sid, CLOSE_UNAUTHORIZED));
                        return true;
                    }
                    let mut client_pub = [0u8; 32];
                    client_pub.copy_from_slice(&payload[1..33]);

                    let rng = SystemRandom::new();
                    let Ok(host_priv) = EphemeralPrivateKey::generate(&X25519, &rng) else {
                        immediate_out.push(encode_close(sid, CLOSE_PROTOCOL_ERROR));
                        return true;
                    };
                    let Ok(host_pub_obj) = host_priv.compute_public_key() else {
                        immediate_out.push(encode_close(sid, CLOSE_PROTOCOL_ERROR));
                        return true;
                    };
                    let mut host_pub = [0u8; 32];
                    host_pub.copy_from_slice(host_pub_obj.as_ref());

                    let Ok(sig) = keypair.sign_e2ee_transcript(&client_pub, &host_pub) else {
                        immediate_out.push(encode_close(sid, CLOSE_PROTOCOL_ERROR));
                        return true;
                    };

                    let peer_key = AgreementPubKey::new(&X25519, &client_pub);
                    let keys_res = agreement::agree_ephemeral(host_priv, &peer_key, |shared| {
                        derive_session_keys(shared, keypair.host_id(), &client_pub, &host_pub)
                    });
                    let Ok(Ok((k_c2h, k_h2c))) = keys_res else {
                        immediate_out.push(encode_close(sid, CLOSE_UNAUTHORIZED));
                        return true;
                    };

                    let mut msg2 = Vec::with_capacity(97);
                    msg2.push(KIND_HOST_HELLO);
                    msg2.extend_from_slice(&host_pub);
                    msg2.extend_from_slice(&sig);
                    immediate_out.push(encode_data(sid, &msg2));
                    sessions.insert(
                        sid,
                        TrackedSession {
                            created_at: Instant::now(),
                            state: HostSessionState::Established(Box::new(EstablishedSession {
                                k_c2h,
                                k_h2c,
                                client_pub,
                                host_pub,
                            })),
                        },
                    );
                }
                HostSessionState::Established(est) => {
                    let EstablishedSession {
                        k_c2h,
                        k_h2c,
                        client_pub,
                        host_pub,
                    } = *est;
                    if payload.is_empty()
                        || !is_valid_tunnel_frame(
                            STAGE_ENC_REQUEST,
                            payload[0],
                            payload.len() as u64,
                        )
                    {
                        immediate_out.push(encode_close(sid, CLOSE_PROTOCOL_ERROR));
                        return true;
                    }
                    let req_aad =
                        build_aad(E2EE_AAD_REQ, keypair.host_id(), &client_pub, &host_pub);
                    let Ok(plain) = aead_open(&k_c2h, 0, &req_aad, &payload[1..]) else {
                        immediate_out.push(encode_close(sid, CLOSE_UNAUTHORIZED));
                        return true;
                    };
                    let Ok(tunnel_req) = serde_json::from_slice::<TunnelHttpRequest>(&plain) else {
                        immediate_out.push(encode_close(sid, CLOSE_PROTOCOL_ERROR));
                        return true;
                    };
                    let Ok(permit) = inflight_sem.clone().try_acquire_owned() else {
                        immediate_out.push(encode_close(sid, CLOSE_PROTOCOL_ERROR));
                        return true;
                    };
                    let host_id = keypair.host_id().to_string();
                    let tx = out_tx.clone();
                    tokio::spawn(async move {
                        let _permit = permit;
                        let tunnel_resp =
                            match forward_to_local_teamd(local_teamd_addr, &tunnel_req).await {
                                Ok(r) => r,
                                Err(err_msg) => TunnelHttpResponse {
                                    status: 502,
                                    body: serde_json::json!({"error": err_msg}).to_string(),
                                },
                            };
                        let res_aad = build_aad(E2EE_AAD_RES, &host_id, &client_pub, &host_pub);
                        let mut frames = Vec::with_capacity(2);
                        if let Some(data_frame) =
                            seal_tunnel_response_frame(sid, &k_h2c, &res_aad, &tunnel_resp)
                        {
                            frames.push(data_frame);
                        }
                        frames.push(encode_close(sid, CLOSE_NORMAL));
                        let _ = tx.send(frames).await;
                    });
                    should_ack_now = true;
                }
            }
        }
        _ => {}
    }
    should_ack_now
}

/// Returns `Ok(true)` if disconnected due to a detected sleep/wake clock jump (reset backoff).
async fn run_single_uplink(
    relay_origin: &str,
    keypair: &HostKeypair,
    local_teamd_addr: SocketAddr,
    connected: &Arc<AtomicBool>,
    stop_rx: &mut watch::Receiver<bool>,
) -> Result<bool, String> {
    let ws_url = format!("{relay_origin}/v1/host/{}", keypair.host_id());
    let (mut ws, _) = tokio::time::timeout(
        Duration::from_secs(10),
        connect_async_with_config(&ws_url, Some(tunnel_ws_config()), false),
    )
    .await
    .map_err(|_| "relay connect timeout".to_string())?
    .map_err(|e| format!("relay connect failed: {e}"))?;

    // 1. Read 32-byte Doriterm v1.13 challenge frame and reply with Ed25519 origin-bound signature.
    let challenge_msg = tokio::time::timeout(Duration::from_secs(10), ws.next())
        .await
        .map_err(|_| "challenge timeout".to_string())?
        .ok_or_else(|| "relay closed before challenge".to_string())?
        .map_err(|e| format!("challenge read error: {e}"))?;
    let Message::Binary(ch_bytes) = challenge_msg else {
        return Err("expected binary challenge frame".to_string());
    };
    if ch_bytes.len() != AUTH_CHALLENGE_LEN {
        return Err(format!("invalid challenge length: {}", ch_bytes.len()));
    }
    let mut challenge = [0u8; AUTH_CHALLENGE_LEN];
    challenge.copy_from_slice(&ch_bytes);
    let reply = keypair.sign_uplink_challenge(relay_origin, &challenge)?;
    ws.send(Message::Binary(reply))
        .await
        .map_err(|e| format!("auth reply send error: {e}"))?;

    // Confirm uplink authentication via ping -> pong while buffering any early MSG_OPEN/binary
    // frames queued by concurrent clients admitted right after uplink registration.
    ws.send(Message::Text("ping".to_string()))
        .await
        .map_err(|e| format!("post-auth ping failed: {e}"))?;
    let mut rx_bytes: u64 = 0;
    let mut last_acked_bytes: u64 = 0;
    let mut early_binary_frames: Vec<Vec<u8>> = Vec::new();
    let confirm_deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let msg = tokio::time::timeout_at(confirm_deadline, ws.next())
            .await
            .map_err(|_| "post-auth pong timeout".to_string())?
            .ok_or_else(|| "relay closed after auth reply".to_string())?
            .map_err(|e| format!("post-auth read error: {e}"))?;
        match msg {
            Message::Text(t) if t == "pong" => break,
            Message::Binary(raw) => {
                rx_bytes = rx_bytes.saturating_add(raw.len() as u64);
                if early_binary_frames.len() < MAX_CONCURRENT_SESSIONS * 2 {
                    early_binary_frames.push(raw);
                }
            }
            Message::Ping(p) => {
                let _ = ws.send(Message::Pong(p)).await;
            }
            Message::Pong(_) => {}
            _ => return Err("relay rejected uplink auth".to_string()),
        }
    }

    connected.store(true, Ordering::SeqCst);

    let mut sessions: HashMap<u32, TrackedSession> = HashMap::new();
    let inflight_sem = Arc::new(Semaphore::new(MAX_CONCURRENT_SESSIONS));
    let (out_tx, mut out_rx) = mpsc::channel::<Vec<Vec<u8>>>(MAX_CONCURRENT_SESSIONS * 2);

    // Process any early binary frames buffered during post-auth ping/pong confirmation.
    let mut immediate_out = Vec::new();
    for raw in early_binary_frames {
        handle_uplink_binary_frame(
            &raw,
            keypair,
            local_teamd_addr,
            &mut sessions,
            &inflight_sem,
            &out_tx,
            &mut immediate_out,
        );
    }
    for frame in immediate_out.drain(..) {
        ws.send(Message::Binary(frame))
            .await
            .map_err(|e| format!("failed sending early uplink frame: {e}"))?;
    }
    if rx_bytes > last_acked_bytes {
        ws.send(Message::Text(format!("a:{rx_bytes}")))
            .await
            .map_err(|e| format!("failed sending early ack: {e}"))?;
        last_acked_bytes = rx_bytes;
    }

    let mut ping_interval = tokio::time::interval(Duration::from_secs(25));
    ping_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    ping_interval.tick().await; // consume immediate tick

    let mut wake_interval = tokio::time::interval(Duration::from_secs(2));
    wake_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    wake_interval.tick().await;
    let mut prev_wall = SystemTime::now();
    let mut prev_mono = Instant::now();

    let mut reap_interval = tokio::time::interval(Duration::from_secs(3));
    reap_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    reap_interval.tick().await;

    loop {
        tokio::select! {
            _ = stop_rx.changed() => {
                if *stop_rx.borrow() {
                    let _ = ws.close(None).await;
                    return Ok(false);
                }
            }
            _ = wake_interval.tick() => {
                if wake_jump_detected(prev_wall, prev_mono) {
                    let _ = ws.close(None).await;
                    return Ok(true);
                }
                prev_wall = SystemTime::now();
                prev_mono = Instant::now();
            }
            _ = ping_interval.tick() => {
                if ws.send(Message::Text("ping".to_string())).await.is_err() {
                    return Err("keepalive ping failed".to_string());
                }
            }
            _ = reap_interval.tick() => {
                let expired: Vec<u32> = sessions
                    .iter()
                    .filter(|(_, s)| s.created_at.elapsed() >= HALF_OPEN_SESSION_TIMEOUT)
                    .map(|(&sid, _)| sid)
                    .collect();
                for sid in expired {
                    sessions.remove(&sid);
                    if ws.send(Message::Binary(encode_close(sid, CLOSE_TIMEOUT))).await.is_err() {
                        return Err("failed closing expired half-open session".to_string());
                    }
                }
                if rx_bytes > last_acked_bytes {
                    if ws.send(Message::Text(format!("a:{rx_bytes}"))).await.is_err() {
                        return Err("failed sending periodic ack".to_string());
                    }
                    last_acked_bytes = rx_bytes;
                }
            }
            Some(frames) = out_rx.recv() => {
                for frame in frames {
                    if ws.send(Message::Binary(frame)).await.is_err() {
                        return Err("failed sending tunnel response frame".to_string());
                    }
                }
                if rx_bytes > last_acked_bytes {
                    if ws.send(Message::Text(format!("a:{rx_bytes}"))).await.is_err() {
                        return Err("failed sending post-response ack".to_string());
                    }
                    last_acked_bytes = rx_bytes;
                }
            }
            maybe_msg = ws.next() => {
                let Some(Ok(msg)) = maybe_msg else {
                    return Err("relay uplink disconnected".to_string());
                };
                match msg {
                    Message::Binary(raw) => {
                        rx_bytes = rx_bytes.saturating_add(raw.len() as u64);
                        immediate_out.clear();
                        let ack_hint = handle_uplink_binary_frame(
                            &raw,
                            keypair,
                            local_teamd_addr,
                            &mut sessions,
                            &inflight_sem,
                            &out_tx,
                            &mut immediate_out,
                        );
                        for frame in immediate_out.drain(..) {
                            if ws.send(Message::Binary(frame)).await.is_err() {
                                return Err("failed sending uplink response frame".to_string());
                            }
                        }
                        if rx_bytes.saturating_sub(last_acked_bytes) >= CREDIT_STEP_BYTES
                            || (ack_hint && rx_bytes > last_acked_bytes)
                        {
                            if ws.send(Message::Text(format!("a:{rx_bytes}"))).await.is_err() {
                                return Err("failed sending host receive ack".to_string());
                            }
                            last_acked_bytes = rx_bytes;
                        }
                    }
                    Message::Text(_) | Message::Pong(_) => {}
                    Message::Ping(p) => {
                        let _ = ws.send(Message::Pong(p)).await;
                    }
                    Message::Close(_) => return Err("relay closed uplink".to_string()),
                    _ => {}
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Client E2EE Transport (used by `peers-reporter`)
// ---------------------------------------------------------------------------

/// Verified client configuration for reaching a host (`teamd`) via `peers-relay`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelayClientConfig {
    pub relay_origin: String,
    pub host_id: String,
    pub host_sign_pub: [u8; 32],
}

impl RelayClientConfig {
    /// Validate `relay_url`, `host_id`, and pinned Ed25519 `host_sign_pub_b64`.
    /// Fails closed if `host_id_of(host_sign_pub) != host_id`.
    pub fn new(
        relay_url: &str,
        host_id: &str,
        host_sign_pub_b64: &str,
    ) -> Result<Self, String> {
        let relay_origin = normalize_relay_origin(relay_url)?;
        let host_id = host_id.trim().to_string();
        if !is_valid_host_id(&host_id) {
            return Err(format!("invalid --relay-host-id: '{host_id}'"));
        }
        let pub_bytes = base64url_decode(host_sign_pub_b64)?;
        if pub_bytes.len() != 32 {
            return Err(format!(
                "--relay-host-pub must decode to 32 bytes (got {})",
                pub_bytes.len()
            ));
        }
        let mut host_sign_pub = [0u8; 32];
        host_sign_pub.copy_from_slice(&pub_bytes);
        if host_id_of(&host_sign_pub) != host_id {
            return Err("--relay-host-pub does not derive --relay-host-id".to_string());
        }
        Ok(Self {
            relay_origin,
            host_id,
            host_sign_pub,
        })
    }
}

/// Async E2EE HTTP request over `peers-relay`.
pub async fn relay_http_request_async(
    cfg: &RelayClientConfig,
    req: &TunnelHttpRequest,
    timeout: Duration,
) -> Result<TunnelHttpResponse, String> {
    tokio::time::timeout(timeout, relay_http_request_inner(cfg, req))
        .await
        .map_err(|_| "relay E2EE request timed out".to_string())?
}

async fn relay_http_request_inner(
    cfg: &RelayClientConfig,
    req: &TunnelHttpRequest,
) -> Result<TunnelHttpResponse, String> {
    let ws_url = format!("{}/v1/client/{}", cfg.relay_origin, cfg.host_id);
    let (mut ws, _) = connect_async_with_config(&ws_url, Some(tunnel_ws_config()), false)
        .await
        .map_err(|e| format!("relay client connect failed: {e}"))?;

    // 1. Send ClientHello (`0x11 || e_client_pub`)
    let rng = SystemRandom::new();
    let client_priv = EphemeralPrivateKey::generate(&X25519, &rng)
        .map_err(|_| "failed generating client ephemeral X25519 key".to_string())?;
    let client_pub_obj = client_priv
        .compute_public_key()
        .map_err(|_| "failed computing client ephemeral pubkey".to_string())?;
    let mut client_pub = [0u8; 32];
    client_pub.copy_from_slice(client_pub_obj.as_ref());

    let mut msg1 = Vec::with_capacity(33);
    msg1.push(KIND_CLIENT_HELLO);
    msg1.extend_from_slice(&client_pub);
    ws.send(Message::Binary(msg1))
        .await
        .map_err(|e| format!("failed sending client hello: {e}"))?;

    // 2. Receive HostHello (`0x12 || e_host_pub(32) || ed25519_sig(64)`) and verify Ed25519 pin!
    let msg2_raw = next_binary_from_relay(&mut ws).await?;
    if msg2_raw.is_empty()
        || !is_valid_tunnel_frame(STAGE_HOST_HELLO, msg2_raw[0], msg2_raw.len() as u64)
    {
        return Err("invalid host hello frame from relay".to_string());
    }
    let mut host_pub = [0u8; 32];
    host_pub.copy_from_slice(&msg2_raw[1..33]);
    let host_sig = &msg2_raw[33..97];

    let sig_input = build_e2ee_sig_input(&cfg.host_id, &client_pub, &host_pub);
    SigPubKey::new(&ED25519, &cfg.host_sign_pub)
        .verify(&sig_input, host_sig)
        .map_err(|_| "host Ed25519 E2EE handshake signature verification failed".to_string())?;

    // 3. Derive shared forward-secret ChaCha20-Poly1305 session keys.
    let peer_key = AgreementPubKey::new(&X25519, &host_pub);
    let (k_c2h, k_h2c) = agreement::agree_ephemeral(client_priv, &peer_key, |shared| {
        derive_session_keys(shared, &cfg.host_id, &client_pub, &host_pub)
    })
    .map_err(|_| "X25519 key agreement failed".to_string())??;

    // 4. Encrypt & send structured HTTP request envelope.
    let req_plain = serde_json::to_vec(req)
        .map_err(|e| format!("failed serializing tunnel request: {e}"))?;
    let req_aad = build_aad(E2EE_AAD_REQ, &cfg.host_id, &client_pub, &host_pub);
    let ct = aead_seal(&k_c2h, 0, &req_aad, &req_plain)?;
    let mut msg3 = Vec::with_capacity(1 + ct.len());
    msg3.push(KIND_ENC_REQUEST);
    msg3.extend_from_slice(&ct);
    ws.send(Message::Binary(msg3))
        .await
        .map_err(|e| format!("failed sending encrypted request: {e}"))?;

    // 5. Receive & decrypt HTTP response envelope.
    let msg4_raw = next_binary_from_relay(&mut ws).await?;
    let _ = ws.close(None).await;
    if msg4_raw.is_empty()
        || !is_valid_tunnel_frame(STAGE_ENC_RESPONSE, msg4_raw[0], msg4_raw.len() as u64)
    {
        return Err("invalid encrypted response frame".to_string());
    }
    let res_aad = build_aad(E2EE_AAD_RES, &cfg.host_id, &client_pub, &host_pub);
    let res_plain = aead_open(&k_h2c, 0, &res_aad, &msg4_raw[1..])?;
    serde_json::from_slice::<TunnelHttpResponse>(&res_plain)
        .map_err(|e| format!("failed decoding tunnel response JSON: {e}"))
}

async fn next_binary_from_relay<S>(ws: &mut S) -> Result<Vec<u8>, String>
where
    S: StreamExt<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin,
{
    loop {
        match ws.next().await {
            Some(Ok(Message::Binary(b))) => return Ok(b),
            Some(Ok(Message::Text(_))) | Some(Ok(Message::Ping(_))) | Some(Ok(Message::Pong(_))) => {
                continue;
            }
            Some(Ok(Message::Close(cf))) => {
                let code = cf.as_ref().map(|c| u16::from(c.code)).unwrap_or(1000);
                return Err(format!("relay closed client session (code {code})"));
            }
            Some(Err(e)) => return Err(format!("relay WebSocket error: {e}")),
            None => return Err("relay stream ended unexpectedly".to_string()),
            _ => continue,
        }
    }
}

/// Blocking wrapper for sync callers like `peers-reporter::ReporterClient`.
pub fn relay_http_request_blocking(
    cfg: &RelayClientConfig,
    req: &TunnelHttpRequest,
    timeout: Duration,
) -> Result<TunnelHttpResponse, String> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("failed creating tokio runtime: {e}"))?;
    rt.block_on(relay_http_request_async(cfg, req, timeout))
}

/// Derive a default relay host keypair path alongside a database file.
pub fn default_relay_key_path(db_path: &Path) -> PathBuf {
    db_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
        .join("relay-host-key.json")
}

/// Sync-friendly background [`crate::RelayServer`] launcher for embedding or integration tests.
pub struct BackgroundRelayHandle {
    addr: SocketAddr,
    stop_tx: Option<watch::Sender<bool>>,
    thread: Option<JoinHandle<()>>,
}

impl BackgroundRelayHandle {
    pub fn start(config: crate::RelayConfig) -> Result<Self, String> {
        let (addr_tx, addr_rx) = std::sync::mpsc::channel();
        let (stop_tx, mut stop_rx) = watch::channel(false);
        let thread = thread::Builder::new()
            .name("peers-relay-bg".to_string())
            .spawn(move || {
                let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                else {
                    let _ = addr_tx.send(Err("failed creating tokio runtime".to_string()));
                    return;
                };
                rt.block_on(async move {
                    match crate::RelayServer::bind(config).await {
                        Ok(server) => {
                            let local = server.local_addr();
                            let _ = addr_tx.send(Ok(local));
                            let _ = server
                                .run(async move {
                                    while !*stop_rx.borrow() {
                                        if stop_rx.changed().await.is_err() {
                                            break;
                                        }
                                    }
                                })
                                .await;
                        }
                        Err(e) => {
                            let _ = addr_tx.send(Err(format!("relay bind failed: {e}")));
                        }
                    }
                });
            })
            .map_err(|e| format!("failed to spawn relay thread: {e}"))?;

        let addr = addr_rx
            .recv_timeout(Duration::from_secs(5))
            .map_err(|_| "timed out waiting for relay bind".to_string())??;
        Ok(Self {
            addr,
            stop_tx: Some(stop_tx),
            thread: Some(thread),
        })
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn shutdown(mut self) {
        self.stop_inner();
    }

    fn stop_inner(&mut self) {
        if let Some(tx) = self.stop_tx.take() {
            let _ = tx.send(true);
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for BackgroundRelayHandle {
    fn drop(&mut self) {
        self.stop_inner();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{RelayConfig, RelayServer};
    use tokio::net::TcpListener;

    #[test]
    fn keypair_persistence_and_client_pin_validation() {
        let dir = std::env::temp_dir().join(format!(
            "peers-tunnel-kp-{}",
            base64url_encode(&[1, 2, 3, 4])
        ));
        let _ = fs::remove_dir_all(&dir);
        let key_path = dir.join("relay-host-key.json");

        let kp1 = HostKeypair::load_or_create(&key_path).unwrap();
        let kp2 = HostKeypair::load_or_create(&key_path).unwrap();
        assert_eq!(kp1.host_id(), kp2.host_id());
        assert_eq!(kp1.sign_pub(), kp2.sign_pub());

        let cfg = RelayClientConfig::new("https://relay.example.com/", kp1.host_id(), &kp1.sign_pub_b64()).unwrap();
        assert_eq!(cfg.relay_origin, "wss://relay.example.com");

        // Mismatched hostId vs sign_pub MUST fail closed!
        let other = HostKeypair::generate().unwrap();
        assert!(RelayClientConfig::new("wss://relay.example.com", other.host_id(), &kp1.sign_pub_b64()).is_err());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn tunnel_http_request_validation_blocks_smuggling_and_admin_paths() {
        let ok = TunnelHttpRequest {
            method: "POST".to_string(),
            path: "/evidence".to_string(),
            headers: vec![("Authorization".to_string(), "Bearer tok_123".to_string())],
            body: "{}".to_string(),
        };
        assert!(validate_tunnel_http_request(&ok).is_ok());

        let health_ok = TunnelHttpRequest {
            method: "GET".to_string(),
            path: "/health".to_string(),
            headers: vec![],
            body: String::new(),
        };
        assert!(validate_tunnel_http_request(&health_ok).is_ok());

        // Wrong method on /health or /mcp rejected
        assert!(validate_tunnel_http_request(&TunnelHttpRequest {
            method: "POST".to_string(),
            path: "/health".to_string(),
            headers: vec![],
            body: String::new(),
        })
        .is_err());
        assert!(validate_tunnel_http_request(&TunnelHttpRequest {
            method: "GET".to_string(),
            path: "/mcp".to_string(),
            headers: vec![("Authorization".to_string(), "Bearer tok_123".to_string())],
            body: String::new(),
        })
        .is_err());

        // Query string smuggling rejected
        assert!(validate_tunnel_http_request(&TunnelHttpRequest {
            method: "POST".to_string(),
            path: "/mcp?bypass=1".to_string(),
            headers: vec![("Authorization".to_string(), "Bearer tok_123".to_string())],
            body: "{}".to_string(),
        })
        .is_err());

        // Unauthenticated /mcp, /heartbeat, /evidence rejected even on AuthMode::None host
        assert!(validate_tunnel_http_request(&TunnelHttpRequest {
            method: "POST".to_string(),
            path: "/mcp".to_string(),
            headers: vec![("Content-Type".to_string(), "application/json".to_string())],
            body: "{}".to_string(),
        })
        .is_err());

        // Duplicate Authorization header smuggling rejected
        assert!(validate_tunnel_http_request(&TunnelHttpRequest {
            method: "POST".to_string(),
            path: "/mcp".to_string(),
            headers: vec![
                ("Authorization".to_string(), "Bearer tok_123".to_string()),
                ("authorization".to_string(), "Basic x".to_string()),
            ],
            body: "{}".to_string(),
        })
        .is_err());

        // Non-allowlisted header rejected
        assert!(validate_tunnel_http_request(&TunnelHttpRequest {
            method: "POST".to_string(),
            path: "/mcp".to_string(),
            headers: vec![
                ("Authorization".to_string(), "Bearer tok_123".to_string()),
                ("Cookie".to_string(), "pt_session=evil".to_string()),
            ],
            body: "{}".to_string(),
        })
        .is_err());

        // Dual Authorization + X-Device-Token rejected
        assert!(validate_tunnel_http_request(&TunnelHttpRequest {
            method: "POST".to_string(),
            path: "/mcp".to_string(),
            headers: vec![
                ("Authorization".to_string(), "Bearer tok_123".to_string()),
                ("X-Device-Token".to_string(), "tok_456".to_string()),
            ],
            body: "{}".to_string(),
        })
        .is_err());

        let bad_path = TunnelHttpRequest {
            method: "GET".to_string(),
            path: "/api/devices".to_string(),
            headers: vec![],
            body: String::new(),
        };
        assert!(validate_tunnel_http_request(&bad_path).is_err());

        let crlf = TunnelHttpRequest {
            method: "POST".to_string(),
            path: "/heartbeat\r\nX-Evil: 1".to_string(),
            headers: vec![("Authorization".to_string(), "Bearer tok_123".to_string())],
            body: String::new(),
        };
        assert!(validate_tunnel_http_request(&crlf).is_err());
    }

    #[tokio::test]
    async fn host_uplink_sends_receive_acks_exceeding_4mib_without_4408_disconnect() {
        let teamd_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let teamd_addr = teamd_listener.local_addr().unwrap();
        let teamd_task = tokio::spawn(async move {
            loop {
                let Ok((mut s, _)) = teamd_listener.accept().await else {
                    break;
                };
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut tmp = [0u8; 16384];
                    loop {
                        let n = s.read(&mut tmp).await.unwrap_or(0);
                        if n == 0 {
                            break;
                        }
                        buf.extend_from_slice(&tmp[..n]);
                        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            let head = String::from_utf8_lossy(&buf[..pos]);
                            let cl: usize = head
                                .lines()
                                .find_map(|l| {
                                    let (k, v) = l.split_once(':')?;
                                    if k.eq_ignore_ascii_case("content-length") {
                                        v.trim().parse().ok()
                                    } else {
                                        None
                                    }
                                })
                                .unwrap_or(0);
                            if buf.len() >= pos + 4 + cl {
                                break;
                            }
                        }
                    }
                    let body = r#"{"ok":true}"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let relay = RelayServer::bind(RelayConfig {
            host: "127.0.0.1".to_string(),
            port: 0,
            ..Default::default()
        })
        .await
        .unwrap();
        let relay_addr = relay.local_addr();
        let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
        let relay_task = tokio::spawn(async move {
            let _ = relay
                .run(async move {
                    let _ = stop_rx.await;
                })
                .await;
        });

        let kp = HostKeypair::generate().unwrap();
        let relay_url = format!("ws://{relay_addr}");
        let uplink =
            HostUplinkHandle::start_with_keypair(&relay_url, kp.clone(), teamd_addr).unwrap();
        let status = uplink.status();
        for _ in 0..40 {
            if status.is_connected() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(status.is_connected());

        // Transfer > 4.8 MiB cumulative inbound traffic (12 x 420 KiB) across sessions on ONE uplink.
        // Without Doriterm v1.13 `a:<total>` host receive-acks, peers-relay kills the uplink at 4 MiB (4408).
        let client_cfg =
            RelayClientConfig::new(&relay_url, kp.host_id(), &kp.sign_pub_b64()).unwrap();
        let payload_blob = "x".repeat(420 * 1024);
        let body = format!(r#"{{"blob":"{payload_blob}"}}"#);
        for i in 0..12 {
            let req = TunnelHttpRequest {
                method: "POST".to_string(),
                path: "/evidence".to_string(),
                headers: vec![
                    ("Authorization".to_string(), "Bearer tok_ack_test".to_string()),
                    ("Content-Type".to_string(), "application/json".to_string()),
                ],
                body: body.clone(),
            };
            let resp = relay_http_request_async(&client_cfg, &req, Duration::from_secs(10))
                .await
                .unwrap_or_else(|e| panic!("request #{i} failed (missing a:<total> ack?): {e}"));
            assert_eq!(resp.status, 200, "request #{i} bad status: {}", resp.body);
            assert!(
                status.is_connected(),
                "uplink disconnected after request #{i}"
            );
        }

        uplink.shutdown();
        let _ = stop_tx.send(());
        let _ = relay_task.await;
        teamd_task.abort();
    }

    #[tokio::test]
    async fn end_to_end_e2ee_tunnel_through_peers_relay_hides_plaintext_and_blocks_mitm() {
        // 1. Start mock loopback teamd HTTP server echoing Authorization + body
        let teamd_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let teamd_addr = teamd_listener.local_addr().unwrap();
        let teamd_task = tokio::spawn(async move {
            for _ in 0..2 {
                let Ok((mut s, _)) = teamd_listener.accept().await else {
                    break;
                };
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut tmp = [0u8; 4096];
                    loop {
                        let n = s.read(&mut tmp).await.unwrap_or(0);
                        if n == 0 {
                            break;
                        }
                        buf.extend_from_slice(&tmp[..n]);
                        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            let head = String::from_utf8_lossy(&buf[..pos]);
                            let cl: usize = head
                                .lines()
                                .find_map(|l| {
                                    let (k, v) = l.split_once(':')?;
                                    if k.eq_ignore_ascii_case("content-length") {
                                        v.trim().parse().ok()
                                    } else {
                                        None
                                    }
                                })
                                .unwrap_or(0);
                            if buf.len() >= pos + 4 + cl {
                                break;
                            }
                        }
                    }
                    let req_str = String::from_utf8_lossy(&buf).into_owned();
                    let body = serde_json::json!({
                        "ok": true,
                        "saw_secret": req_str.contains("SUPER_SECRET_BEARER_TOKEN_999"),
                        "saw_evidence": req_str.contains("SENSITIVE_EVIDENCE_DIFF_XYZ"),
                    })
                    .to_string();
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        // 2. Start real peers-relay server
        let relay = RelayServer::bind(RelayConfig {
            host: "127.0.0.1".to_string(),
            port: 0,
            ..Default::default()
        })
        .await
        .unwrap();
        let relay_addr = relay.local_addr();
        let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
        let relay_task = tokio::spawn(async move {
            let _ = relay
                .run(async move {
                    let _ = stop_rx.await;
                })
                .await;
        });

        // 3. Start HostUplinkBridge connecting local teamd -> peers-relay
        let kp = HostKeypair::generate().unwrap();
        let relay_url = format!("ws://{relay_addr}");
        let uplink = HostUplinkHandle::start_with_keypair(&relay_url, kp.clone(), teamd_addr).unwrap();
        let status = uplink.status();
        for _ in 0..40 {
            if status.is_connected() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(status.is_connected(), "uplink did not connect to peers-relay");

        // 4. Client sends E2EE POST /evidence through peers-relay!
        let client_cfg = RelayClientConfig::new(&relay_url, kp.host_id(), &kp.sign_pub_b64()).unwrap();
        let req = TunnelHttpRequest {
            method: "POST".to_string(),
            path: "/evidence".to_string(),
            headers: vec![
                ("Authorization".to_string(), "Bearer SUPER_SECRET_BEARER_TOKEN_999".to_string()),
                ("Content-Type".to_string(), "application/json".to_string()),
            ],
            body: r#"{"diff":"SENSITIVE_EVIDENCE_DIFF_XYZ"}"#.to_string(),
        };
        let resp = relay_http_request_async(&client_cfg, &req, Duration::from_secs(5))
            .await
            .expect("E2EE tunnel request failed");
        assert_eq!(resp.status, 200, "unexpected tunnel status: {}", resp.body);
        let v: serde_json::Value = serde_json::from_str(&resp.body).unwrap();
        assert_eq!(v["ok"], true);
        assert_eq!(v["saw_secret"], true);
        assert_eq!(v["saw_evidence"], true);

        // Verify AEAD ciphertext does not leak plaintext Bearer token or evidence diff
        let rng = SystemRandom::new();
        let ep1 = EphemeralPrivateKey::generate(&X25519, &rng).unwrap();
        let ep2 = EphemeralPrivateKey::generate(&X25519, &rng).unwrap();
        let mut p1 = [0u8; 32];
        p1.copy_from_slice(ep1.compute_public_key().unwrap().as_ref());
        let mut p2 = [0u8; 32];
        p2.copy_from_slice(ep2.compute_public_key().unwrap().as_ref());
        let (k_c2h, _) = agreement::agree_ephemeral(ep1, &AgreementPubKey::new(&X25519, &p2), |s| {
            derive_session_keys(s, kp.host_id(), &p1, &p2)
        })
        .unwrap()
        .unwrap();
        let plain = serde_json::to_vec(&req).unwrap();
        let aad = build_aad(E2EE_AAD_REQ, kp.host_id(), &p1, &p2);
        let ct = aead_seal(&k_c2h, 0, &aad, &plain).unwrap();
        assert!(
            !ct.windows(b"SUPER_SECRET_BEARER_TOKEN_999".len())
                .any(|w| w == b"SUPER_SECRET_BEARER_TOKEN_999"),
            "ciphertext must never contain plaintext token"
        );
        assert!(
            !ct.windows(b"SENSITIVE_EVIDENCE_DIFF_XYZ".len())
                .any(|w| w == b"SENSITIVE_EVIDENCE_DIFF_XYZ"),
            "ciphertext must never contain plaintext evidence"
        );

        // 5. Verify active-MitM key substitution is cryptographically rejected:
        //    even if a rogue relay sends a HostHello signed by a different keypair,
        //    client verification fails BEFORE sending Msg3!
        let rogue_kp = HostKeypair::generate().unwrap();
        let mut wrong_pin_cfg = client_cfg.clone();
        wrong_pin_cfg.host_sign_pub = *rogue_kp.sign_pub();
        let mitm_err = relay_http_request_async(&wrong_pin_cfg, &req, Duration::from_secs(5))
            .await
            .unwrap_err();
        assert!(
            mitm_err.contains("signature verification failed"),
            "expected signature rejection, got: {mitm_err}"
        );

        uplink.shutdown();
        let _ = stop_tx.send(());
        let _ = relay_task.await;
        teamd_task.abort();
    }

    #[test]
    fn relay_invariants_lockstep_guards_nonce_exhaustion_and_oversize() {
        let key = LessSafeKey::new(UnboundKey::new(&CHACHA20_POLY1305, &[0x42u8; 32]).unwrap());
        // Exhausted u64::MAX nonce sentinel MUST fail closed before AEAD seal/open.
        assert!(checked_next_nonce_counter(0).is_ok());
        assert_eq!(checked_next_nonce_counter(0).unwrap(), 1);
        assert!(checked_next_nonce_counter(u64::MAX).is_err());
        assert!(aead_seal(&key, u64::MAX, b"aad", b"hi").is_err());
        assert!(aead_open(&key, u64::MAX, b"aad", &[0u8; 32]).is_err());

        // Plaintext at MAX_TUNNEL_PLAINTEXT_BYTES succeeds; +1 fails closed.
        let max_plain = vec![0x11u8; peers_relay_invariants::MAX_TUNNEL_PLAINTEXT_BYTES_U64 as usize];
        let ct = aead_seal(&key, 0, b"aad", &max_plain).unwrap();
        assert_eq!(
            ct.len() + 1 + crate::wire::MUX_HEADER_LEN,
            peers_relay_invariants::sealed_tunnel_frame_len(max_plain.len() as u64) as usize
        );
        assert!(ct.len() + 1 + crate::wire::MUX_HEADER_LEN <= MAX_MESSAGE_BYTES);

        let too_big = vec![0x11u8; peers_relay_invariants::MAX_TUNNEL_PLAINTEXT_BYTES_U64 as usize + 1];
        assert!(aead_seal(&key, 0, b"aad", &too_big).is_err());
    }
}
