//! Zero-dependency scalar invariant kernel for the `peers-team` task state machine.
//!
//! Designed as a pure, pointer-free, `#![no_std]`-compatible Profile v1 Rust crate
//! so Google Anneal (`cargo-anneal`) can formally verify its safety, anti-bypass,
//! and lease-bound invariants directly on captured MIR in Lean 4 without external
//! crate dependencies.
//!
//! Status code mapping (kept in lockstep with `teamd_core::state_machine`):
//! - `0`: `queued`
//! - `1`: `dispatched`
//! - `2`: `accepted`
//! - `3`: `running`
//! - `4`: `verifying`
//! - `5`: `verified`
//! - `6`: `requeued`
//! - `7`: `blocked`
//! - `8`: `done` (terminal)
//! - `9`: `cancelled` (terminal)
//! - `10`: `human_closed` (terminal)
//! - `>= 11`: unknown / invalid (`STATUS_UNKNOWN = 255`)

#![no_std]

pub const STATUS_QUEUED: u8 = 0;
pub const STATUS_DISPATCHED: u8 = 1;
pub const STATUS_ACCEPTED: u8 = 2;
pub const STATUS_RUNNING: u8 = 3;
pub const STATUS_VERIFYING: u8 = 4;
pub const STATUS_VERIFIED: u8 = 5;
pub const STATUS_REQUEUED: u8 = 6;
pub const STATUS_BLOCKED: u8 = 7;
pub const STATUS_DONE: u8 = 8;
pub const STATUS_CANCELLED: u8 = 9;
pub const STATUS_HUMAN_CLOSED: u8 = 10;
pub const STATUS_UNKNOWN: u8 = 255;

pub const TTL_DISPATCHED_MS: i64 = 10 * 60 * 1000;
pub const TTL_ACCEPTED_MS: i64 = 10 * 60 * 1000;
pub const TTL_RUNNING_EXPLORE_MS: i64 = 10 * 60 * 1000;
pub const TTL_RUNNING_CODING_MS: i64 = 60 * 60 * 1000;
pub const TTL_VERIFYING_MS: i64 = 30 * 60 * 1000;

const BIT_QUEUED: u16 = 1u16 << STATUS_QUEUED;
const BIT_DISPATCHED: u16 = 1u16 << STATUS_DISPATCHED;
const BIT_ACCEPTED: u16 = 1u16 << STATUS_ACCEPTED;
const BIT_RUNNING: u16 = 1u16 << STATUS_RUNNING;
const BIT_VERIFYING: u16 = 1u16 << STATUS_VERIFYING;
const BIT_VERIFIED: u16 = 1u16 << STATUS_VERIFIED;
const BIT_REQUEUED: u16 = 1u16 << STATUS_REQUEUED;
const BIT_BLOCKED: u16 = 1u16 << STATUS_BLOCKED;
const BIT_DONE: u16 = 1u16 << STATUS_DONE;
const BIT_CANCELLED: u16 = 1u16 << STATUS_CANCELLED;
const BIT_HUMAN_CLOSED: u16 = 1u16 << STATUS_HUMAN_CLOSED;

const MASK_QUEUED: u16 = BIT_DISPATCHED | BIT_BLOCKED | BIT_CANCELLED | BIT_HUMAN_CLOSED;
const MASK_DISPATCHED: u16 =
    BIT_ACCEPTED | BIT_RUNNING | BIT_REQUEUED | BIT_BLOCKED | BIT_CANCELLED | BIT_HUMAN_CLOSED;
const MASK_ACCEPTED: u16 =
    BIT_RUNNING | BIT_REQUEUED | BIT_BLOCKED | BIT_CANCELLED | BIT_HUMAN_CLOSED;
const MASK_RUNNING: u16 =
    BIT_VERIFYING | BIT_REQUEUED | BIT_BLOCKED | BIT_CANCELLED | BIT_HUMAN_CLOSED;
const MASK_VERIFYING: u16 =
    BIT_VERIFIED | BIT_RUNNING | BIT_REQUEUED | BIT_BLOCKED | BIT_CANCELLED | BIT_HUMAN_CLOSED;
const MASK_VERIFIED: u16 =
    BIT_DONE | BIT_REQUEUED | BIT_BLOCKED | BIT_CANCELLED | BIT_HUMAN_CLOSED;
const MASK_REQUEUED: u16 = BIT_QUEUED | BIT_BLOCKED | BIT_CANCELLED | BIT_HUMAN_CLOSED;
const MASK_BLOCKED: u16 = BIT_QUEUED | BIT_REQUEUED | BIT_CANCELLED | BIT_HUMAN_CLOSED;

/// Return `true` iff `status` is one of the three terminal task states
/// (`done`, `cancelled`, `human_closed`).
pub fn is_terminal_code(status: u8) -> bool {
    match status {
        STATUS_DONE | STATUS_CANCELLED | STATUS_HUMAN_CLOSED => true,
        _ => false,
    }
}

/// Return `true` iff transitioning from `src` to `dst` is permitted by the
/// `peers-team` task state machine.
///
/// Key formal invariants verified by Anneal (`proof/Spec.lean`):
/// - Terminal states (`8..=10`) have no outgoing transitions.
/// - No state may transition to itself (`src == dst` is always `false`).
/// - Only `verified` (`5`) may transition to `done` (`8`) (anti-bypass gate).
/// - Invalid/unknown states (`>= 11`) are rejected as both source and destination.
/// - Every non-terminal valid state (`0..=7`) can always transition to
///   `cancelled` (`9`) or `human_closed` (`10`).
pub fn can_transition_code(src: u8, dst: u8) -> bool {
    if src > STATUS_BLOCKED {
        false
    } else if dst > STATUS_HUMAN_CLOSED {
        false
    } else {
        let mask: u16 = match src {
            STATUS_QUEUED => MASK_QUEUED,
            STATUS_DISPATCHED => MASK_DISPATCHED,
            STATUS_ACCEPTED => MASK_ACCEPTED,
            STATUS_RUNNING => MASK_RUNNING,
            STATUS_VERIFYING => MASK_VERIFYING,
            STATUS_VERIFIED => MASK_VERIFIED,
            STATUS_REQUEUED => MASK_REQUEUED,
            _ => MASK_BLOCKED,
        };
        let dst_bit: u16 = match dst {
            STATUS_QUEUED => BIT_QUEUED,
            STATUS_DISPATCHED => BIT_DISPATCHED,
            STATUS_ACCEPTED => BIT_ACCEPTED,
            STATUS_RUNNING => BIT_RUNNING,
            STATUS_VERIFYING => BIT_VERIFYING,
            STATUS_VERIFIED => BIT_VERIFIED,
            STATUS_REQUEUED => BIT_REQUEUED,
            STATUS_BLOCKED => BIT_BLOCKED,
            STATUS_DONE => BIT_DONE,
            STATUS_CANCELLED => BIT_CANCELLED,
            _ => BIT_HUMAN_CLOSED,
        };
        (mask & dst_bit) != 0
    }
}

/// Return the lease duration in milliseconds for `status`, or `0` when the
/// status does not carry an active lease.
///
/// Key formal invariants verified by Anneal (`proof/Spec.lean`):
/// - Active leased states (`dispatched`, `accepted`, `running`, `verifying`)
///   always yield a TTL in `[TTL_DISPATCHED_MS, TTL_RUNNING_CODING_MS]` (`[600_000, 3_600_000]`).
/// - Explore runs (`is_explore == true`) have a strictly shorter lease than
///   coding runs (`is_explore == false`).
/// - All non-leased states (including `queued`, `verified`, `requeued`, `blocked`,
///   all terminal states, and unknown codes `>= 11`) return `0`.
pub fn lease_ttl_ms(status: u8, is_explore: bool) -> i64 {
    match status {
        STATUS_DISPATCHED => TTL_DISPATCHED_MS,
        STATUS_ACCEPTED => TTL_ACCEPTED_MS,
        STATUS_RUNNING => {
            if is_explore {
                TTL_RUNNING_EXPLORE_MS
            } else {
                TTL_RUNNING_CODING_MS
            }
        }
        STATUS_VERIFYING => TTL_VERIFYING_MS,
        _ => 0,
    }
}
