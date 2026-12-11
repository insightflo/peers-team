//! Zero-dependency scalar access-control invariant kernel for `peers-team`.
//!
//! Designed as a pure, pointer-free, `#![no_std]`-compatible Profile v1 Rust crate
//! so Google Anneal (`cargo-anneal`) can formally verify its owner-only access
//! management, self-lockout prevention, single-use pairing code enforcement,
//! revocation monotonicity, and DPoP binding laws directly on captured MIR in
//! Lean 4 without external crate dependencies.
//!
//! Caller kind mapping:
//! - `0`: `CALLER_ANONYMOUS`
//! - `1`: `CALLER_OWNER_CREDENTIAL` (paired browser session, DPoP credential, or local host token)
//! - `2`: `CALLER_OWNER_SESSION` (verified human password or Cloudflare Access session)
//! - `3`: `CALLER_MACHINE` (`peers-reporter` / MCP device token)
//! - `>= 4`: unknown / invalid (fail-closed)
//!
//! Pairing code state mapping:
//! - `0`: `PAIR_ISSUED`
//! - `1`: `PAIR_CONSUMED`
//! - `2`: `PAIR_REVOKED`
//! - `>= 3`: unknown / invalid (fail-closed)
//!
//! Credential state mapping:
//! - `0`: `CRED_ACTIVE`
//! - `1`: `CRED_REVOKED`
//! - `>= 2`: unknown / invalid (fail-closed)

#![no_std]

pub const CALLER_ANONYMOUS: u8 = 0;
pub const CALLER_OWNER_CREDENTIAL: u8 = 1;
pub const CALLER_OWNER_SESSION: u8 = 2;
pub const CALLER_MACHINE: u8 = 3;

pub const PAIR_ISSUED: u8 = 0;
pub const PAIR_CONSUMED: u8 = 1;
pub const PAIR_REVOKED: u8 = 2;

pub const CRED_ACTIVE: u8 = 0;
pub const CRED_REVOKED: u8 = 1;

/// Body 0: Return `true` iff `caller_kind` is permitted to manage access
/// (create/revoke credentials, pairing codes, or access policy).
///
/// Key formal invariants verified by Anneal (`proof/Spec.lean`):
/// - Only authenticated human owners (`CALLER_OWNER_CREDENTIAL = 1` or
///   `CALLER_OWNER_SESSION = 2`) may manage access.
/// - Anonymous (`0`), machine (`3`), and all unknown caller kinds (`>= 4`)
///   are strictly rejected (`false`).
pub fn can_manage_access(caller_kind: u8) -> bool {
    caller_kind == CALLER_OWNER_CREDENTIAL || caller_kind == CALLER_OWNER_SESSION
}

/// Body 1: Return `true` iff `caller_kind` is permitted to enable
/// `require_sign_in` (self-lockout prevention guard).
///
/// Key formal invariants verified by Anneal (`proof/Spec.lean`):
/// - Only authenticated human owners (`CALLER_OWNER_CREDENTIAL = 1` or
///   `CALLER_OWNER_SESSION = 2`) may enable `require_sign_in`.
/// - Anonymous (`0`), machine (`3`), and all unknown caller kinds (`>= 4`)
///   are strictly rejected (`false`) so an unauthenticated or machine caller
///   can never lock the human owner out of the control tower.
pub fn can_enable_require_sign_in(caller_kind: u8) -> bool {
    caller_kind == CALLER_OWNER_CREDENTIAL || caller_kind == CALLER_OWNER_SESSION
}

/// Body 2: Return `true` iff a pairing code in `pair_state` with expiry flag
/// `is_expired` may be consumed.
///
/// Key formal invariants verified by Anneal (`proof/Spec.lean`):
/// - Succeeds (`true`) iff `pair_state == PAIR_ISSUED (0)` and `is_expired == false`.
/// - Expired (`is_expired == true`), already consumed (`1`), revoked (`2`), and
///   unknown (`>= 3`) pairing codes are strictly rejected (`false`).
pub fn can_consume_pairing_code(pair_state: u8, is_expired: bool) -> bool {
    if is_expired {
        false
    } else {
        pair_state == PAIR_ISSUED
    }
}

/// Body 3: Return `true` iff a credential in `cred_state` may be accepted for a
/// request given `is_expired`, `requires_dpop`, and `dpop_verified`.
///
/// Key formal invariants verified by Anneal (`proof/Spec.lean`):
/// - Revoked (`1`), expired (`is_expired == true`), or unknown (`>= 2`)
///   credentials are strictly rejected (`false`) (revocation monotonicity).
/// - DPoP-bound credentials (`requires_dpop == true`) without a verified DPoP
///   proof (`dpop_verified == false`) are strictly rejected (`false`).
/// - Active (`0`), unexpired (`false`) credentials succeed when DPoP is not
///   required (`requires_dpop == false`) or when DPoP is verified
///   (`dpop_verified == true`).
pub fn can_use_credential(
    cred_state: u8,
    is_expired: bool,
    requires_dpop: bool,
    dpop_verified: bool,
) -> bool {
    if cred_state != CRED_ACTIVE {
        false
    } else if is_expired {
        false
    } else if requires_dpop {
        dpop_verified
    } else {
        true
    }
}
