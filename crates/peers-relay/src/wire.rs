//! Pure Doriterm v1.13 wire protocol codec, identity derivation, and Ed25519
//! host authentication verification.

use ring::digest;
use ring::signature::{self, UnparsedPublicKey};
use std::fmt;

/// Crate version reported by `/healthz`.
pub const RELAY_VERSION: &str = env!("CARGO_PKG_VERSION");
/// Implemented Doriterm `docs/transport.md` contract version.
pub const RELAY_CONTRACT_VERSION: &str = "1.13";

/// Domain separator prefixed to host auth signatures.
pub const AUTH_DOMAIN_PREFIX: &[u8] = b"doriface-relay-v1";
/// Host auth random challenge length in bytes.
pub const AUTH_CHALLENGE_LEN: usize = 32;
/// Host auth reply length in bytes: `signPub(32) || ed25519_sig(64)`.
pub const AUTH_REPLY_LEN: usize = 96;

/// Binary mux frame header length: `[type: u8][sessionId: u32 LE]`.
pub const MUX_HEADER_LEN: usize = peers_relay_invariants::MUX_HEADER_LEN_U64 as usize;
/// Maximum WebSocket binary message size (1 MiB).
pub const MAX_MESSAGE_BYTES: usize = peers_relay_invariants::MAX_MESSAGE_BYTES_U64 as usize;
/// Maximum `DATA` payload size so `[header(5) || payload] <= 1 MiB`.
pub const MAX_DATA_PAYLOAD_BYTES: usize = peers_relay_invariants::MAX_DATA_PAYLOAD_BYTES_U64 as usize;
/// Maximum unacked bytes in flight before closing a socket with `4408`.
pub const MAX_UNACKED_BYTES: u64 = 4 * 1024 * 1024;
/// Minimum coalescing step for `6 CREDIT` and `c:<bytes>` emissions (64 KiB).
pub const CREDIT_STEP_BYTES: u64 = 64 * 1024;
/// Maximum IEEE-754 safe integer (`2^53 - 1`), upper bound for v1.9 `expiresAt`.
pub const MAX_SAFE_INTEGER: u64 = peers_relay_invariants::MAX_SAFE_INTEGER_U64;

// Binary mux frame types.
pub const MSG_OPEN: u8 = 1;
pub const MSG_DATA: u8 = 2;
pub const MSG_CLOSE: u8 = 3;
pub const MSG_PAIR_SLOT: u8 = 4;
pub const MSG_PAIR_SLOT_ACK: u8 = 5;
pub const MSG_CREDIT: u8 = 6;
pub const MSG_PASS: u8 = 7;
pub const MSG_BATCH: u8 = 8;

// `PAIR_SLOT_ACK` status codes.
pub const PAIR_STATUS_REGISTERED: u8 = 0;
pub const PAIR_STATUS_TAKEN: u8 = 1;
pub const PAIR_STATUS_MALFORMED: u8 = 2;

// Doriterm relay WebSocket close codes.
pub const CLOSE_NORMAL: u16 = 1000;
pub const CLOSE_MESSAGE_TOO_BIG: u16 = 1009;
pub const CLOSE_PROTOCOL_ERROR: u16 = 4402;
pub const CLOSE_UNAUTHORIZED: u16 = 4403;
pub const CLOSE_HOST_OFFLINE: u16 = 4404;
pub const CLOSE_TIMEOUT: u16 = 4408;
pub const CLOSE_REPLACED: u16 = 4409;
pub const CLOSE_INVALID_PAIR: u16 = 4410;
pub const CLOSE_RATE_LIMITED: u16 = 4429;

const RFC4648_BASE32_LOWER: &[u8; 32] = b"abcdefghijklmnopqrstuvwxyz234567";
const BASE64URL_ALPHABET: &[u8; 64] =
    b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WireError {
    FrameTooShort,
    FrameTooLarge,
    InvalidAuthLength,
    HostIdMismatch,
    InvalidSignature,
    InvalidSlot,
    InvalidClosePayload,
    InvalidCreditPayload,
    InvalidBatch,
    NestedBatch,
    InvalidControlText,
}

impl fmt::Display for WireError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            WireError::FrameTooShort => write!(f, "mux frame shorter than 5 bytes"),
            WireError::FrameTooLarge => write!(f, "frame exceeds 1 MiB limit"),
            WireError::InvalidAuthLength => write!(f, "host auth reply must be 96 bytes"),
            WireError::HostIdMismatch => write!(f, "signPub does not derive requested hostId"),
            WireError::InvalidSignature => write!(f, "Ed25519 signature verification failed"),
            WireError::InvalidSlot => write!(f, "invalid 3-char Crockford Base32 slot"),
            WireError::InvalidClosePayload => write!(f, "CLOSE payload must be 2 bytes (u16 LE)"),
            WireError::InvalidCreditPayload => write!(f, "CREDIT payload must be 4 bytes (u32 LE)"),
            WireError::InvalidBatch => write!(f, "malformed BATCH container"),
            WireError::NestedBatch => write!(f, "nested BATCH frame is forbidden"),
            WireError::InvalidControlText => write!(f, "invalid text control message"),
        }
    }
}

impl std::error::Error for WireError {}

/// Lowercase RFC 4648 base32 encoding without padding (`abcdefghijklmnopqrstuvwxyz234567`).
pub fn base32_rfc4648_lower_nopad(bytes: &[u8]) -> String {
    let mut out = String::with_capacity((bytes.len() * 8).div_ceil(5));
    let mut acc: u32 = 0;
    let mut bits: u32 = 0;
    for &b in bytes {
        acc = (acc << 8) | u32::from(b);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            let idx = ((acc >> bits) & 0x1f) as usize;
            out.push(RFC4648_BASE32_LOWER[idx] as char);
        }
    }
    if bits > 0 {
        let idx = ((acc << (5 - bits)) & 0x1f) as usize;
        out.push(RFC4648_BASE32_LOWER[idx] as char);
    }
    out
}

/// Derive a 26-character Doriterm `hostId` from a 32-byte Ed25519 public key:
/// `rfc4648_base32_lower_nopad(SHA-256(signPub)[0..16])`.
pub fn host_id_of(sign_pub: &[u8; 32]) -> String {
    let hash = digest::digest(&digest::SHA256, sign_pub);
    base32_rfc4648_lower_nopad(&hash.as_ref()[..16])
}

/// Validate a 26-character lowercase RFC 4648 base32 `hostId` (`[a-z2-7]{26}`).
pub fn is_valid_host_id(s: &str) -> bool {
    s.len() == 26
        && s.bytes()
            .all(|b| matches!(b, b'a'..=b'z' | b'2'..=b'7'))
}

/// Check if a single byte is an uppercase Crockford Base32 character (`[0-9A-HJKMNP-TV-Z]`).
pub fn is_crockford_char(b: u8) -> bool {
    peers_relay_invariants::is_crockford_char(b)
}

/// Check if 3 bytes form a strict uppercase Crockford Base32 slot.
pub fn is_crockford_slot_bytes(b: &[u8]) -> bool {
    b.len() == 3 && b.iter().copied().all(is_crockford_char)
}

/// Normalize a slot string to uppercase and validate 3 Crockford Base32 characters.
pub fn normalize_crockford_slot(s: &str) -> Option<String> {
    if s.len() != 3 || !s.is_ascii() {
        return None;
    }
    let upper = s.to_ascii_uppercase();
    if is_crockford_slot_bytes(upper.as_bytes()) {
        Some(upper)
    } else {
        None
    }
}

/// Standard RFC 4648 §5 base64url encoding without `=` padding.
pub fn base64url_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity((bytes.len() * 4).div_ceil(3));
    let mut chunks = bytes.chunks_exact(3);
    for chunk in chunks.by_ref() {
        let n = (u32::from(chunk[0]) << 16) | (u32::from(chunk[1]) << 8) | u32::from(chunk[2]);
        out.push(BASE64URL_ALPHABET[((n >> 18) & 0x3f) as usize] as char);
        out.push(BASE64URL_ALPHABET[((n >> 12) & 0x3f) as usize] as char);
        out.push(BASE64URL_ALPHABET[((n >> 6) & 0x3f) as usize] as char);
        out.push(BASE64URL_ALPHABET[(n & 0x3f) as usize] as char);
    }
    match chunks.remainder() {
        [a] => {
            let n = u32::from(*a) << 16;
            out.push(BASE64URL_ALPHABET[((n >> 18) & 0x3f) as usize] as char);
            out.push(BASE64URL_ALPHABET[((n >> 12) & 0x3f) as usize] as char);
        }
        [a, b] => {
            let n = (u32::from(*a) << 16) | (u32::from(*b) << 8);
            out.push(BASE64URL_ALPHABET[((n >> 18) & 0x3f) as usize] as char);
            out.push(BASE64URL_ALPHABET[((n >> 12) & 0x3f) as usize] as char);
            out.push(BASE64URL_ALPHABET[((n >> 6) & 0x3f) as usize] as char);
        }
        _ => {}
    }
    out
}

/// Build the exact signed message for Doriterm host uplink authentication:
/// `b"doriface-relay-v1" || relay_origin || host_id || challenge`.
pub fn build_host_auth_message(relay_origin: &str, host_id: &str, challenge: &[u8; 32]) -> Vec<u8> {
    let mut msg =
        Vec::with_capacity(AUTH_DOMAIN_PREFIX.len() + relay_origin.len() + host_id.len() + 32);
    msg.extend_from_slice(AUTH_DOMAIN_PREFIX);
    msg.extend_from_slice(relay_origin.as_bytes());
    msg.extend_from_slice(host_id.as_bytes());
    msg.extend_from_slice(challenge);
    msg
}

/// Verify a host's 96-byte auth reply (`signPub(32) || ed25519_sig(64)`) against
/// `relay_origin`, `host_id`, and `challenge`. Returns `signPub` on success.
pub fn verify_host_auth_reply(
    relay_origin: &str,
    host_id: &str,
    challenge: &[u8; 32],
    reply: &[u8],
) -> Result<[u8; 32], WireError> {
    if reply.len() != AUTH_REPLY_LEN {
        return Err(WireError::InvalidAuthLength);
    }
    let mut sign_pub = [0u8; 32];
    sign_pub.copy_from_slice(&reply[..32]);
    let sig = &reply[32..96];

    if host_id_of(&sign_pub) != host_id {
        return Err(WireError::HostIdMismatch);
    }

    let msg = build_host_auth_message(relay_origin, host_id, challenge);
    UnparsedPublicKey::new(&signature::ED25519, &sign_pub)
        .verify(&msg, sig)
        .map_err(|_| WireError::InvalidSignature)?;

    Ok(sign_pub)
}

/// Borrowed view of a decoded 5-byte-header binary mux frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MuxFrame<'a> {
    pub msg_type: u8,
    pub sid: u32,
    pub payload: &'a [u8],
}

/// Decode a single binary mux frame `[type u8][sessionId u32 LE][payload]`.
pub fn decode_mux_frame(raw: &[u8]) -> Result<MuxFrame<'_>, WireError> {
    let raw_len = raw.len() as u64;
    match peers_relay_invariants::classify_mux_frame_len(raw_len) {
        peers_relay_invariants::MUX_FRAME_TOO_SHORT => return Err(WireError::FrameTooShort),
        peers_relay_invariants::MUX_FRAME_TOO_LARGE => return Err(WireError::FrameTooLarge),
        _ => {}
    }
    let payload_len = peers_relay_invariants::mux_payload_len(raw_len) as usize;
    let msg_type = raw[0];
    let sid = u32::from_le_bytes([raw[1], raw[2], raw[3], raw[4]]);
    Ok(MuxFrame {
        msg_type,
        sid,
        payload: &raw[MUX_HEADER_LEN..MUX_HEADER_LEN + payload_len],
    })
}

/// Encode a single binary mux frame `[type u8][sessionId u32 LE][payload]`.
pub fn encode_mux_frame(msg_type: u8, sid: u32, payload: &[u8]) -> Vec<u8> {
    let mut buf = Vec::with_capacity(MUX_HEADER_LEN + payload.len());
    buf.push(msg_type);
    buf.extend_from_slice(&sid.to_le_bytes());
    buf.extend_from_slice(payload);
    buf
}

pub fn encode_open(sid: u32, pair_slot: Option<&[u8; 3]>) -> Vec<u8> {
    match pair_slot {
        Some(slot) => encode_mux_frame(MSG_OPEN, sid, slot),
        None => encode_mux_frame(MSG_OPEN, sid, &[]),
    }
}

pub fn encode_data(sid: u32, payload: &[u8]) -> Vec<u8> {
    encode_mux_frame(MSG_DATA, sid, payload)
}

pub fn encode_close(sid: u32, code: u16) -> Vec<u8> {
    encode_mux_frame(MSG_CLOSE, sid, &code.to_le_bytes())
}

pub fn encode_pair_slot_ack(status: u8, slot: &[u8; 3]) -> Vec<u8> {
    let payload = [status, slot[0], slot[1], slot[2]];
    encode_mux_frame(MSG_PAIR_SLOT_ACK, 0, &payload)
}

pub fn encode_credit(sid: u32, bytes: u32) -> Vec<u8> {
    encode_mux_frame(MSG_CREDIT, sid, &bytes.to_le_bytes())
}

pub fn encode_pass_clock(relay_now_ms: u64) -> Vec<u8> {
    encode_mux_frame(MSG_PASS, 0, &relay_now_ms.to_be_bytes())
}

pub fn encode_batch(inner_frames: &[Vec<u8>]) -> Vec<u8> {
    let total_payload: usize = inner_frames.iter().map(|f| 4 + f.len()).sum();
    let mut buf = Vec::with_capacity(MUX_HEADER_LEN + total_payload);
    buf.push(MSG_BATCH);
    buf.extend_from_slice(&0u32.to_le_bytes());
    for frame in inner_frames {
        buf.extend_from_slice(&(frame.len() as u32).to_le_bytes());
        buf.extend_from_slice(frame);
    }
    buf
}

/// Decode a `3 CLOSE` payload (`u16 LE`).
pub fn decode_close_code(payload: &[u8]) -> Result<u16, WireError> {
    if payload.len() != 2 {
        return Err(WireError::InvalidClosePayload);
    }
    Ok(u16::from_le_bytes([payload[0], payload[1]]))
}

/// Decode a `6 CREDIT` payload (`u32 LE`).
pub fn decode_credit_bytes(payload: &[u8]) -> Result<u32, WireError> {
    if payload.len() != 4 {
        return Err(WireError::InvalidCreditPayload);
    }
    Ok(u32::from_le_bytes([
        payload[0], payload[1], payload[2], payload[3],
    ]))
}

/// Optional v1.9 signed metadata carried verbatim by `PAIR_SLOT`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairSlotSignature {
    pub expires_at: u64,
    pub slot_sig: [u8; 64],
}

/// Parsed `4 PAIR_SLOT` payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PairSlotAction {
    /// Empty payload: clear the host's currently registered slot.
    Clear,
    /// Valid 3-char Crockford prefix, but invalid payload length or `expiresAt > 2^53 - 1`.
    /// Relay responds with `5 PAIR_SLOT_ACK` status `2` (Malformed).
    Malformed { slot: [u8; 3] },
    /// Valid unsigned (35B) or signed v1.9 (107B) slot registration.
    Register {
        slot: [u8; 3],
        noise_static_pub: [u8; 32],
        signed: Option<PairSlotSignature>,
    },
}

/// Decode a `4 PAIR_SLOT` payload.
/// Returns `Err(WireError::InvalidSlot)` if non-empty payload does not begin with
/// 3 strict uppercase Crockford Base32 bytes (caller must close uplink with `4402`).
pub fn decode_pair_slot(payload: &[u8]) -> Result<PairSlotAction, WireError> {
    let payload_len = payload.len() as u64;
    let initial_class = peers_relay_invariants::classify_pair_slot_header(payload_len, 0);
    if initial_class == peers_relay_invariants::PAIR_SLOT_CLEAR {
        return Ok(PairSlotAction::Clear);
    }
    if initial_class == peers_relay_invariants::PAIR_SLOT_TOO_SHORT
        || !is_crockford_slot_bytes(&payload[..3])
    {
        return Err(WireError::InvalidSlot);
    }
    let slot = [payload[0], payload[1], payload[2]];
    let expires_at = if payload.len() == peers_relay_invariants::PAIR_SLOT_SIGNED_LEN_U64 as usize {
        let mut exp_bytes = [0u8; 8];
        exp_bytes.copy_from_slice(&payload[35..43]);
        u64::from_be_bytes(exp_bytes)
    } else {
        0
    };
    match peers_relay_invariants::classify_pair_slot_header(payload_len, expires_at) {
        peers_relay_invariants::PAIR_SLOT_REGISTER_UNSIGNED => {
            let mut noise_static_pub = [0u8; 32];
            noise_static_pub.copy_from_slice(&payload[3..35]);
            Ok(PairSlotAction::Register {
                slot,
                noise_static_pub,
                signed: None,
            })
        }
        peers_relay_invariants::PAIR_SLOT_REGISTER_SIGNED => {
            let mut noise_static_pub = [0u8; 32];
            noise_static_pub.copy_from_slice(&payload[3..35]);
            let mut slot_sig = [0u8; 64];
            slot_sig.copy_from_slice(&payload[43..107]);
            Ok(PairSlotAction::Register {
                slot,
                noise_static_pub,
                signed: Some(PairSlotSignature {
                    expires_at,
                    slot_sig,
                }),
            })
        }
        _ => Ok(PairSlotAction::Malformed { slot }),
    }
}

/// Decode an `8 BATCH` payload into its constituent inner frames.
/// Validates every inner frame header, non-empty batch, exact byte boundary match,
/// `len >= 5`, `len <= 1 MiB`, and rejects nested `8 BATCH` frames.
pub fn decode_batch(payload: &[u8]) -> Result<Vec<MuxFrame<'_>>, WireError> {
    if payload.is_empty() {
        return Err(WireError::InvalidBatch);
    }
    let mut frames = Vec::new();
    let mut offset = 0usize;
    while offset < payload.len() {
        if payload.len() - offset < 4 {
            return Err(WireError::InvalidBatch);
        }
        let len = u32::from_le_bytes([
            payload[offset],
            payload[offset + 1],
            payload[offset + 2],
            payload[offset + 3],
        ]) as usize;
        offset += 4;
        if peers_relay_invariants::classify_mux_frame_len(len as u64)
            != peers_relay_invariants::MUX_FRAME_OK
        {
            return Err(WireError::InvalidBatch);
        }
        if payload.len() - offset < len {
            return Err(WireError::InvalidBatch);
        }
        let inner = decode_mux_frame(&payload[offset..offset + len])?;
        match peers_relay_invariants::classify_batch_inner(inner.msg_type, len as u64) {
            peers_relay_invariants::BATCH_INNER_OK => {}
            peers_relay_invariants::BATCH_INNER_NESTED => return Err(WireError::NestedBatch),
            _ => return Err(WireError::InvalidBatch),
        }
        frames.push(inner);
        offset += len;
    }
    if frames.is_empty() {
        return Err(WireError::InvalidBatch);
    }
    Ok(frames)
}

/// Parsed WebSocket text control message (`"ping"` or `"a:<total>"`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlText {
    Ping,
    Ack(u64),
}

/// Parse an incoming WebSocket text control frame from a host or client.
pub fn parse_control_text(text: &str) -> Result<ControlText, WireError> {
    if text == "ping" {
        return Ok(ControlText::Ping);
    }
    if let Some(rest) = text.strip_prefix("a:") {
        if rest.is_empty() || !rest.bytes().all(|b| b.is_ascii_digit()) {
            return Err(WireError::InvalidControlText);
        }
        let n = rest
            .parse::<u64>()
            .map_err(|_| WireError::InvalidControlText)?;
        return Ok(ControlText::Ack(n));
    }
    Err(WireError::InvalidControlText)
}

/// Clamp arbitrary `u16` close codes to RFC 6455 wire-sendable WebSocket close codes.
pub fn sanitize_close_code(code: u16) -> u16 {
    match code {
        1000..=1003 | 1007..=1011 | 3000..=4999 => code,
        _ => CLOSE_NORMAL,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::rand::SystemRandom;
    use ring::signature::{Ed25519KeyPair, KeyPair};

    #[test]
    fn rfc4648_base32_vectors_and_host_id() {
        assert_eq!(base32_rfc4648_lower_nopad(b""), "");
        assert_eq!(base32_rfc4648_lower_nopad(b"f"), "my");
        assert_eq!(base32_rfc4648_lower_nopad(b"fo"), "mzxq");
        assert_eq!(base32_rfc4648_lower_nopad(b"foo"), "mzxw6");
        assert_eq!(base32_rfc4648_lower_nopad(b"foob"), "mzxw6yq");
        assert_eq!(base32_rfc4648_lower_nopad(b"fooba"), "mzxw6ytb");
        assert_eq!(base32_rfc4648_lower_nopad(b"foobar"), "mzxw6ytboi");

        let pk = [0x42u8; 32];
        let id = host_id_of(&pk);
        assert_eq!(id.len(), 26);
        assert!(is_valid_host_id(&id));
        assert!(!is_valid_host_id(&id.to_uppercase()));
        assert!(!is_valid_host_id("short"));
        assert!(!is_valid_host_id("aaaaaaaaaaaaaaaaaaaaaaaaa8"));
    }

    #[test]
    fn base64url_and_crockford_helpers() {
        assert_eq!(base64url_encode(b""), "");
        assert_eq!(base64url_encode(b"f"), "Zg");
        assert_eq!(base64url_encode(b"fo"), "Zm8");
        assert_eq!(base64url_encode(b"foo"), "Zm9v");
        assert_eq!(base64url_encode(&[0xfb, 0xff, 0xfe]), "-__-");
        assert_eq!(base64url_encode(&[0x11u8; 32]).len(), 43);
        assert_eq!(base64url_encode(&[0x22u8; 64]).len(), 86);

        assert_eq!(normalize_crockford_slot("7k9"), Some("7K9".to_string()));
        assert_eq!(normalize_crockford_slot("0Z9"), Some("0Z9".to_string()));
        assert_eq!(normalize_crockford_slot("I12"), None);
        assert_eq!(normalize_crockford_slot("L12"), None);
        assert_eq!(normalize_crockford_slot("O12"), None);
        assert_eq!(normalize_crockford_slot("U12"), None);
        assert_eq!(normalize_crockford_slot("AB"), None);
        assert_eq!(normalize_crockford_slot("ABCD"), None);
        assert!(!is_crockford_slot_bytes(b"7k9"));
        assert!(is_crockford_slot_bytes(b"7K9"));
    }

    #[test]
    fn ed25519_host_auth_verify() {
        let rng = SystemRandom::new();
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
        let kp = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap();
        let mut sign_pub = [0u8; 32];
        sign_pub.copy_from_slice(kp.public_key().as_ref());
        let host_id = host_id_of(&sign_pub);
        let challenge = [0xABu8; 32];
        let origin = "wss://relay.example.com";

        let msg = build_host_auth_message(origin, &host_id, &challenge);
        let sig = kp.sign(&msg);
        let mut reply = Vec::with_capacity(96);
        reply.extend_from_slice(&sign_pub);
        reply.extend_from_slice(sig.as_ref());

        assert_eq!(
            verify_host_auth_reply(origin, &host_id, &challenge, &reply).unwrap(),
            sign_pub
        );
        // Wrong origin fails.
        assert_eq!(
            verify_host_auth_reply("wss://evil.example.com", &host_id, &challenge, &reply),
            Err(WireError::InvalidSignature)
        );
        // Wrong hostId fails.
        let other_id = host_id_of(&[0x99u8; 32]);
        assert_eq!(
            verify_host_auth_reply(origin, &other_id, &challenge, &reply),
            Err(WireError::HostIdMismatch)
        );
        // Wrong length fails.
        assert_eq!(
            verify_host_auth_reply(origin, &host_id, &challenge, &reply[..95]),
            Err(WireError::InvalidAuthLength)
        );
    }

    #[test]
    fn mux_and_pair_slot_and_batch_codec() {
        let data = encode_data(42, b"hello");
        let f = decode_mux_frame(&data).unwrap();
        assert_eq!(f.msg_type, MSG_DATA);
        assert_eq!(f.sid, 42);
        assert_eq!(f.payload, b"hello");

        assert_eq!(decode_mux_frame(&[1, 2, 3, 4]), Err(WireError::FrameTooShort));

        // Pair slot: clear, invalid prefix, malformed len, unsigned 35B, signed 107B, expiresAt overflow.
        assert_eq!(decode_pair_slot(&[]).unwrap(), PairSlotAction::Clear);
        assert_eq!(decode_pair_slot(b"abc"), Err(WireError::InvalidSlot));
        assert_eq!(decode_pair_slot(b"I23"), Err(WireError::InvalidSlot));
        assert_eq!(
            decode_pair_slot(b"7K9extra").unwrap(),
            PairSlotAction::Malformed { slot: *b"7K9" }
        );

        let mut unsigned = Vec::new();
        unsigned.extend_from_slice(b"7K9");
        unsigned.extend_from_slice(&[0x33u8; 32]);
        assert_eq!(
            decode_pair_slot(&unsigned).unwrap(),
            PairSlotAction::Register {
                slot: *b"7K9",
                noise_static_pub: [0x33u8; 32],
                signed: None,
            }
        );

        let mut signed = unsigned.clone();
        signed.extend_from_slice(&MAX_SAFE_INTEGER.to_be_bytes());
        signed.extend_from_slice(&[0x55u8; 64]);
        assert_eq!(
            decode_pair_slot(&signed).unwrap(),
            PairSlotAction::Register {
                slot: *b"7K9",
                noise_static_pub: [0x33u8; 32],
                signed: Some(PairSlotSignature {
                    expires_at: MAX_SAFE_INTEGER,
                    slot_sig: [0x55u8; 64],
                }),
            }
        );

        let mut bad_exp = unsigned.clone();
        bad_exp.extend_from_slice(&(MAX_SAFE_INTEGER + 1).to_be_bytes());
        bad_exp.extend_from_slice(&[0x55u8; 64]);
        assert_eq!(
            decode_pair_slot(&bad_exp).unwrap(),
            PairSlotAction::Malformed { slot: *b"7K9" }
        );

        // Batch encode/decode + nested rejection.
        let batch_wire = encode_batch(&[encode_data(1, b"a"), encode_credit(1, 65536)]);
        let outer = decode_mux_frame(&batch_wire).unwrap();
        assert_eq!(outer.msg_type, MSG_BATCH);
        assert_eq!(outer.sid, 0);
        let inner = decode_batch(outer.payload).unwrap();
        assert_eq!(inner.len(), 2);
        assert_eq!(inner[0].msg_type, MSG_DATA);
        assert_eq!(inner[0].payload, b"a");
        assert_eq!(inner[1].msg_type, MSG_CREDIT);
        assert_eq!(decode_credit_bytes(inner[1].payload).unwrap(), 65536);

        let nested = encode_batch(&[batch_wire]);
        let nested_outer = decode_mux_frame(&nested).unwrap();
        assert_eq!(decode_batch(nested_outer.payload), Err(WireError::NestedBatch));
        assert_eq!(decode_batch(&[]), Err(WireError::InvalidBatch));
    }

    #[test]
    fn control_text_parsing() {
        assert_eq!(parse_control_text("ping").unwrap(), ControlText::Ping);
        assert_eq!(parse_control_text("a:0").unwrap(), ControlText::Ack(0));
        assert_eq!(
            parse_control_text("a:123456").unwrap(),
            ControlText::Ack(123456)
        );
        assert!(parse_control_text("a:").is_err());
        assert!(parse_control_text("a:-1").is_err());
        assert!(parse_control_text("a:+1").is_err());
        assert!(parse_control_text("a: 1").is_err());
        assert!(parse_control_text("pong").is_err());
    }
}
