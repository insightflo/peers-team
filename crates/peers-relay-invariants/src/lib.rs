//! Pure `#![no_std]`, zero-dependency scalar protocol invariants for `peers-relay`
//! (Doriterm v1.13 wire framing + ChaCha20-Poly1305 blind E2EE tunnel).
//!
//! Verified whole-crate in Lean 4 via Google Anneal (`cargo anneal verify`,
//! `proof/Spec.lean` & `proof/Proof.lean`), and invoked directly by
//! `crates/peers-relay/src/{wire.rs, tunnel.rs}` as the single source of truth.
//!
//! All functions stay strictly inside Anneal Profile v1 (pure scalar arithmetic,
//! acyclic control flow, zero heap allocation, zero `unsafe`, zero panics).

#![no_std]

/// Binary mux frame header length: `[type: u8][sessionId: u32 LE]`.
pub const MUX_HEADER_LEN_U64: u64 = 5;
/// Maximum WebSocket binary message size (1 MiB).
pub const MAX_MESSAGE_BYTES_U64: u64 = 1_048_576;
/// Maximum `DATA` payload size (`MAX_MESSAGE_BYTES_U64 - MUX_HEADER_LEN_U64`).
pub const MAX_DATA_PAYLOAD_BYTES_U64: u64 = 1_048_571;
/// Maximum JSON plaintext size accepted by `aead_seal` (`MAX_DATA_PAYLOAD_BYTES_U64 - 64`).
pub const MAX_TUNNEL_PLAINTEXT_BYTES_U64: u64 = 1_048_507;
/// Wire overhead of a sealed E2EE tunnel `DATA` frame:
/// `MUX_HEADER_LEN (5) + KIND (1) + POLY1305_TAG (16) = 22`.
pub const TUNNEL_FRAME_OVERHEAD_BYTES_U64: u64 = 22;
/// Minimum length of an encrypted tunnel payload (`KIND (1) + POLY1305_TAG (16) = 17`).
pub const MIN_ENC_FRAME_LEN_U64: u64 = 17;
/// Exact `ClientHello` payload length (`0x11 || x25519_pub(32)`).
pub const CLIENT_HELLO_LEN_U64: u64 = 33;
/// Exact `HostHello` payload length (`0x12 || x25519_pub(32) || ed25519_sig(64)`).
pub const HOST_HELLO_LEN_U64: u64 = 97;

/// Maximum IEEE-754 safe integer (`2^53 - 1`), upper bound for v1.9 `PAIR_SLOT` `expiresAt`.
pub const MAX_SAFE_INTEGER_U64: u64 = 9_007_199_254_740_991;
/// `PAIR_SLOT` Crockford slot prefix length (`3` ASCII bytes).
pub const PAIR_SLOT_PREFIX_LEN_U64: u64 = 3;
/// Unsigned `PAIR_SLOT` payload length (`slot(3) || noise_static_pub(32)`).
pub const PAIR_SLOT_UNSIGNED_LEN_U64: u64 = 35;
/// Signed v1.9 `PAIR_SLOT` payload length (`slot(3) || noise_static_pub(32) || expiresAt(8) || sig(64)`).
pub const PAIR_SLOT_SIGNED_LEN_U64: u64 = 107;

/// Maximum `u64` value (`2^64 - 1`), reserved as the exhausted AEAD nonce sentinel.
pub const U64_MAX: u64 = 18_446_744_073_709_551_615;

/// Binary mux `BATCH` message type (forbidden inside another `BATCH`).
pub const MSG_BATCH_CODE: u8 = 8;

/// Mux frame length classification codes returned by [`classify_mux_frame_len`].
pub const MUX_FRAME_OK: u8 = 0;
pub const MUX_FRAME_TOO_SHORT: u8 = 1;
pub const MUX_FRAME_TOO_LARGE: u8 = 2;

/// Batch inner-frame classification codes returned by [`classify_batch_inner`].
pub const BATCH_INNER_OK: u8 = 0;
pub const BATCH_INNER_BAD_LEN: u8 = 1;
pub const BATCH_INNER_NESTED: u8 = 2;

/// `PAIR_SLOT` payload classification codes returned by [`classify_pair_slot_header`].
pub const PAIR_SLOT_CLEAR: u8 = 0;
pub const PAIR_SLOT_TOO_SHORT: u8 = 1;
pub const PAIR_SLOT_REGISTER_UNSIGNED: u8 = 2;
pub const PAIR_SLOT_REGISTER_SIGNED: u8 = 3;
pub const PAIR_SLOT_MALFORMED: u8 = 4;

/// E2EE tunnel handshake/data stage codes passed to [`is_valid_tunnel_frame`].
pub const STAGE_CLIENT_HELLO: u8 = 0;
pub const STAGE_HOST_HELLO: u8 = 1;
pub const STAGE_ENC_REQUEST: u8 = 2;
pub const STAGE_ENC_RESPONSE: u8 = 3;

/// E2EE tunnel frame kind tags.
pub const KIND_CLIENT_HELLO: u8 = 0x11;
pub const KIND_HOST_HELLO: u8 = 0x12;
pub const KIND_ENC_REQUEST: u8 = 0x13;
pub const KIND_ENC_RESPONSE: u8 = 0x14;

/// Precomputed bitmask of valid uppercase Crockford Base32 offsets relative to `b'0'` (`48..=90`).
/// Bits `0..=9` (`'0'..'9'`), `17..=24` (`'A'..'H'`), `26..=27` (`'J'..'K'`),
/// `29..=30` (`'M'..'N'`), `32..=36` (`'P'..'T'`), `38..=42` (`'V'..'Z'`).
/// Ambiguous symbols `'I'` (`73`), `'L'` (`76`), `'O'` (`79`), `'U'` (`85`) are clear.
const CROCKFORD_OFFSET_MASK: u64 = 0x0000_07df_6dfe_03ff;

/// Body 0: Check whether `b` is a strict uppercase Crockford Base32 byte (`[0-9A-HJKMNP-TV-Z]`).
pub fn is_crockford_char(b: u8) -> bool {
    if b < 48 {
        false
    } else if b > 90 {
        false
    } else {
        let shift: u8 = b - 48;
        ((CROCKFORD_OFFSET_MASK >> shift) & 1) != 0
    }
}

/// Body 1: Classify a raw binary mux frame length against `[5, 1_048_576]`.
pub fn classify_mux_frame_len(raw_len: u64) -> u8 {
    if raw_len < MUX_HEADER_LEN_U64 {
        MUX_FRAME_TOO_SHORT
    } else if raw_len > MAX_MESSAGE_BYTES_U64 {
        MUX_FRAME_TOO_LARGE
    } else {
        MUX_FRAME_OK
    }
}

/// Body 2: Compute the payload length (`raw_len - 5`) for a valid binary mux frame, or `0`
/// if `raw_len` falls outside `[5, 1_048_576]`.
pub fn mux_payload_len(raw_len: u64) -> u64 {
    if raw_len < MUX_HEADER_LEN_U64 {
        0
    } else if raw_len > MAX_MESSAGE_BYTES_U64 {
        0
    } else {
        raw_len - MUX_HEADER_LEN_U64
    }
}

/// Body 3: Validate an inner frame inside an `8 BATCH` container.
/// Rejects out-of-range lengths (`< 5` or `> 1_048_576`) and forbids nested `8 BATCH` frames.
pub fn classify_batch_inner(msg_type: u8, inner_len: u64) -> u8 {
    if inner_len < MUX_HEADER_LEN_U64 {
        BATCH_INNER_BAD_LEN
    } else if inner_len > MAX_MESSAGE_BYTES_U64 {
        BATCH_INNER_BAD_LEN
    } else if msg_type == MSG_BATCH_CODE {
        BATCH_INNER_NESTED
    } else {
        BATCH_INNER_OK
    }
}

/// Body 4: Compute the total sealed mux wire length (`plain_len + 22`) if `plain_len` is within
/// `MAX_TUNNEL_PLAINTEXT_BYTES_U64` (`1_048_507`), guaranteeing the resulting frame stays strictly
/// below the 1 MiB Doriterm wire limit (`<= 1_048_529 <= 1_048_576`). Returns `0` when rejected.
pub fn sealed_tunnel_frame_len(plain_len: u64) -> u64 {
    if plain_len <= MAX_TUNNEL_PLAINTEXT_BYTES_U64 {
        plain_len + TUNNEL_FRAME_OVERHEAD_BYTES_U64
    } else {
        0
    }
}

/// Body 5: Strictly monotonic AEAD nonce counter step.
/// Advances `counter` to `counter + 1` whenever `counter < u64::MAX`, and saturates at
/// `u64::MAX` (never wrapping to `0`) so callers detect exhaustion (`next == counter`) and rekey.
pub fn next_aead_nonce(counter: u64) -> u64 {
    if counter < U64_MAX {
        counter + 1
    } else {
        U64_MAX
    }
}

/// Body 6: Validate `(stage, kind, payload_len)` for the 4-stage blind E2EE tunnel protocol.
/// Enforces exact handshake sizes (`33` for `ClientHello`, `97` for `HostHello`), minimum
/// Poly1305 tag length (`>= 17`) and 1 MiB payload ceiling (`<= 1_048_571`) for encrypted frames,
/// and rejects any unknown stage or mismatched kind tag.
pub fn is_valid_tunnel_frame(stage: u8, kind: u8, payload_len: u64) -> bool {
    match stage {
        STAGE_CLIENT_HELLO => (kind == KIND_CLIENT_HELLO) & (payload_len == CLIENT_HELLO_LEN_U64),
        STAGE_HOST_HELLO => (kind == KIND_HOST_HELLO) & (payload_len == HOST_HELLO_LEN_U64),
        STAGE_ENC_REQUEST => {
            (kind == KIND_ENC_REQUEST)
                & (payload_len >= MIN_ENC_FRAME_LEN_U64)
                & (payload_len <= MAX_DATA_PAYLOAD_BYTES_U64)
        }
        STAGE_ENC_RESPONSE => {
            (kind == KIND_ENC_RESPONSE)
                & (payload_len >= MIN_ENC_FRAME_LEN_U64)
                & (payload_len <= MAX_DATA_PAYLOAD_BYTES_U64)
        }
        _ => false,
    }
}

/// Body 7: Classify a `4 PAIR_SLOT` payload by length and v1.9 `expires_at` bound (`<= 2^53 - 1`).
pub fn classify_pair_slot_header(payload_len: u64, expires_at: u64) -> u8 {
    if payload_len == 0 {
        PAIR_SLOT_CLEAR
    } else if payload_len < PAIR_SLOT_PREFIX_LEN_U64 {
        PAIR_SLOT_TOO_SHORT
    } else if payload_len == PAIR_SLOT_UNSIGNED_LEN_U64 {
        PAIR_SLOT_REGISTER_UNSIGNED
    } else if payload_len == PAIR_SLOT_SIGNED_LEN_U64 {
        if expires_at <= MAX_SAFE_INTEGER_U64 {
            PAIR_SLOT_REGISTER_SIGNED
        } else {
            PAIR_SLOT_MALFORMED
        }
    } else {
        PAIR_SLOT_MALFORMED
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crockford_char_exact_32_symbol_alphabet() {
        let mut count = 0usize;
        for b in 0u8..=255 {
            let expected = matches!(
                b,
                b'0'..=b'9'
                    | b'A'..=b'H'
                    | b'J'..=b'K'
                    | b'M'..=b'N'
                    | b'P'..=b'T'
                    | b'V'..=b'Z'
            );
            assert_eq!(is_crockford_char(b), expected, "mismatch at byte {b}");
            if expected {
                count += 1;
            }
        }
        assert_eq!(count, 32);
        for excluded in [b'I', b'L', b'O', b'U', b'a', b'z', 0, 127, 128, 255] {
            assert!(!is_crockford_char(excluded));
        }
    }

    #[test]
    fn mux_frame_len_and_payload_round_trip() {
        for raw in 0u64..5 {
            assert_eq!(classify_mux_frame_len(raw), MUX_FRAME_TOO_SHORT);
            assert_eq!(mux_payload_len(raw), 0);
        }
        for raw in [5u64, 6, 96, 65_536, MAX_MESSAGE_BYTES_U64] {
            assert_eq!(classify_mux_frame_len(raw), MUX_FRAME_OK);
            let p = mux_payload_len(raw);
            assert_eq!(p + MUX_HEADER_LEN_U64, raw);
            assert!(p <= MAX_DATA_PAYLOAD_BYTES_U64);
        }
        for raw in [MAX_MESSAGE_BYTES_U64 + 1, u64::MAX] {
            assert_eq!(classify_mux_frame_len(raw), MUX_FRAME_TOO_LARGE);
            assert_eq!(mux_payload_len(raw), 0);
        }
    }

    #[test]
    fn batch_inner_forbids_nested_batch_and_invalid_lengths() {
        assert_eq!(classify_batch_inner(2, 4), BATCH_INNER_BAD_LEN);
        assert_eq!(
            classify_batch_inner(2, MAX_MESSAGE_BYTES_U64 + 1),
            BATCH_INNER_BAD_LEN
        );
        assert_eq!(classify_batch_inner(MSG_BATCH_CODE, 4), BATCH_INNER_BAD_LEN);
        assert_eq!(
            classify_batch_inner(MSG_BATCH_CODE, 5),
            BATCH_INNER_NESTED
        );
        assert_eq!(
            classify_batch_inner(MSG_BATCH_CODE, MAX_MESSAGE_BYTES_U64),
            BATCH_INNER_NESTED
        );
        assert_eq!(classify_batch_inner(2, 5), BATCH_INNER_OK);
        assert_eq!(
            classify_batch_inner(6, MAX_MESSAGE_BYTES_U64),
            BATCH_INNER_OK
        );
    }

    #[test]
    fn sealed_tunnel_frame_never_exceeds_1mib_limit() {
        assert_eq!(sealed_tunnel_frame_len(0), TUNNEL_FRAME_OVERHEAD_BYTES_U64);
        let max_wire = sealed_tunnel_frame_len(MAX_TUNNEL_PLAINTEXT_BYTES_U64);
        assert_eq!(
            max_wire,
            MAX_TUNNEL_PLAINTEXT_BYTES_U64 + TUNNEL_FRAME_OVERHEAD_BYTES_U64
        );
        assert!(max_wire <= MAX_MESSAGE_BYTES_U64);
        assert_eq!(sealed_tunnel_frame_len(MAX_TUNNEL_PLAINTEXT_BYTES_U64 + 1), 0);
        assert_eq!(sealed_tunnel_frame_len(u64::MAX), 0);
    }

    #[test]
    fn nonce_counter_monotonic_and_never_wraps() {
        assert_eq!(next_aead_nonce(0), 1);
        assert_eq!(next_aead_nonce(1), 2);
        assert_eq!(next_aead_nonce(U64_MAX - 1), U64_MAX);
        assert_eq!(next_aead_nonce(U64_MAX), U64_MAX);
        assert_ne!(next_aead_nonce(U64_MAX), 0);
    }

    #[test]
    fn tunnel_frame_stage_kind_and_length_matrix() {
        assert!(is_valid_tunnel_frame(STAGE_CLIENT_HELLO, KIND_CLIENT_HELLO, 33));
        assert!(!is_valid_tunnel_frame(STAGE_CLIENT_HELLO, KIND_CLIENT_HELLO, 32));
        assert!(!is_valid_tunnel_frame(STAGE_CLIENT_HELLO, KIND_HOST_HELLO, 33));

        assert!(is_valid_tunnel_frame(STAGE_HOST_HELLO, KIND_HOST_HELLO, 97));
        assert!(!is_valid_tunnel_frame(STAGE_HOST_HELLO, KIND_HOST_HELLO, 96));
        assert!(!is_valid_tunnel_frame(STAGE_HOST_HELLO, KIND_CLIENT_HELLO, 97));

        assert!(!is_valid_tunnel_frame(STAGE_ENC_REQUEST, KIND_ENC_REQUEST, 16));
        assert!(is_valid_tunnel_frame(STAGE_ENC_REQUEST, KIND_ENC_REQUEST, 17));
        assert!(is_valid_tunnel_frame(
            STAGE_ENC_REQUEST,
            KIND_ENC_REQUEST,
            MAX_DATA_PAYLOAD_BYTES_U64
        ));
        assert!(!is_valid_tunnel_frame(
            STAGE_ENC_REQUEST,
            KIND_ENC_REQUEST,
            MAX_DATA_PAYLOAD_BYTES_U64 + 1
        ));
        assert!(!is_valid_tunnel_frame(STAGE_ENC_REQUEST, KIND_ENC_RESPONSE, 17));

        assert!(!is_valid_tunnel_frame(STAGE_ENC_RESPONSE, KIND_ENC_RESPONSE, 16));
        assert!(is_valid_tunnel_frame(STAGE_ENC_RESPONSE, KIND_ENC_RESPONSE, 17));
        assert!(is_valid_tunnel_frame(
            STAGE_ENC_RESPONSE,
            KIND_ENC_RESPONSE,
            MAX_DATA_PAYLOAD_BYTES_U64
        ));
        assert!(!is_valid_tunnel_frame(
            STAGE_ENC_RESPONSE,
            KIND_ENC_RESPONSE,
            MAX_DATA_PAYLOAD_BYTES_U64 + 1
        ));

        assert!(!is_valid_tunnel_frame(4, KIND_CLIENT_HELLO, 33));
        assert!(!is_valid_tunnel_frame(255, KIND_ENC_REQUEST, 17));
    }

    #[test]
    fn pair_slot_header_respects_max_safe_integer() {
        assert_eq!(classify_pair_slot_header(0, 0), PAIR_SLOT_CLEAR);
        assert_eq!(classify_pair_slot_header(1, 0), PAIR_SLOT_TOO_SHORT);
        assert_eq!(classify_pair_slot_header(2, 0), PAIR_SLOT_TOO_SHORT);
        assert_eq!(
            classify_pair_slot_header(35, u64::MAX),
            PAIR_SLOT_REGISTER_UNSIGNED
        );
        assert_eq!(
            classify_pair_slot_header(107, MAX_SAFE_INTEGER_U64),
            PAIR_SLOT_REGISTER_SIGNED
        );
        assert_eq!(
            classify_pair_slot_header(107, MAX_SAFE_INTEGER_U64 + 1),
            PAIR_SLOT_MALFORMED
        );
        assert_eq!(
            classify_pair_slot_header(107, u64::MAX),
            PAIR_SLOT_MALFORMED
        );
        assert_eq!(classify_pair_slot_header(3, 0), PAIR_SLOT_MALFORMED);
        assert_eq!(classify_pair_slot_header(106, 0), PAIR_SLOT_MALFORMED);
    }
}
