//! Exhaustive unit tests for `teamd-access-invariants`.
//!
//! Every function is checked over its whole input domain (all 256 `u8` codes
//! × every `bool` combination) against an independently written oracle, and
//! against the laws pinned in `proof/Spec.lean`.

use teamd_access_invariants::*;

const BOOLS: [bool; 2] = [false, true];

fn oracle_owner(kind: u8) -> bool {
    matches!(kind, 1 | 2)
}

fn oracle_pairing(state: u8, expired: bool) -> bool {
    state == 0 && !expired
}

fn oracle_credential(state: u8, expired: bool, requires_dpop: bool, dpop_verified: bool) -> bool {
    if state != 0 || expired {
        return false;
    }
    if requires_dpop {
        dpop_verified
    } else {
        true
    }
}

#[test]
fn constants_are_pinned() {
    assert_eq!(CALLER_ANONYMOUS, 0);
    assert_eq!(CALLER_OWNER_CREDENTIAL, 1);
    assert_eq!(CALLER_OWNER_SESSION, 2);
    assert_eq!(CALLER_MACHINE, 3);
    assert_eq!(PAIR_ISSUED, 0);
    assert_eq!(PAIR_CONSUMED, 1);
    assert_eq!(PAIR_REVOKED, 2);
    assert_eq!(CRED_ACTIVE, 0);
    assert_eq!(CRED_REVOKED, 1);
}

#[test]
fn manage_access_matches_oracle_for_all_u8() {
    for kind in 0..=u8::MAX {
        assert_eq!(can_manage_access(kind), oracle_owner(kind), "kind={kind}");
    }
}

#[test]
fn enable_require_sign_in_matches_oracle_for_all_u8() {
    for kind in 0..=u8::MAX {
        assert_eq!(
            can_enable_require_sign_in(kind),
            oracle_owner(kind),
            "kind={kind}"
        );
    }
}

#[test]
fn law1_non_owner_callers_always_denied() {
    for kind in (0..=u8::MAX).filter(|k| *k == 0 || *k >= 3) {
        assert!(!can_manage_access(kind), "kind={kind}");
        assert!(!can_enable_require_sign_in(kind), "kind={kind}");
    }
    assert!(!can_manage_access(CALLER_ANONYMOUS));
    assert!(!can_manage_access(CALLER_MACHINE));
    assert!(!can_enable_require_sign_in(CALLER_ANONYMOUS));
    assert!(!can_enable_require_sign_in(CALLER_MACHINE));
}

#[test]
fn law2_human_owners_always_allowed() {
    for kind in [CALLER_OWNER_CREDENTIAL, CALLER_OWNER_SESSION] {
        assert!(can_manage_access(kind), "kind={kind}");
        assert!(can_enable_require_sign_in(kind), "kind={kind}");
    }
}

#[test]
fn pairing_code_matches_oracle_for_all_inputs() {
    for state in 0..=u8::MAX {
        for expired in BOOLS {
            assert_eq!(
                can_consume_pairing_code(state, expired),
                oracle_pairing(state, expired),
                "state={state} expired={expired}"
            );
        }
    }
}

#[test]
fn law3_pairing_code_single_use_and_expiring() {
    for state in 0..=u8::MAX {
        // Expired codes can never be consumed, whatever their state.
        assert!(!can_consume_pairing_code(state, true), "state={state}");
        // Consumed (1), revoked (2) and unknown (>= 3) codes can never be consumed.
        if state != PAIR_ISSUED {
            for expired in BOOLS {
                assert!(
                    !can_consume_pairing_code(state, expired),
                    "state={state} expired={expired}"
                );
            }
        }
    }
    assert!(can_consume_pairing_code(PAIR_ISSUED, false));
    assert!(!can_consume_pairing_code(PAIR_CONSUMED, false));
    assert!(!can_consume_pairing_code(PAIR_REVOKED, false));
    assert!(!can_consume_pairing_code(PAIR_ISSUED, true));
}

#[test]
fn credential_matches_oracle_for_all_inputs() {
    for state in 0..=u8::MAX {
        for expired in BOOLS {
            for requires_dpop in BOOLS {
                for dpop_verified in BOOLS {
                    assert_eq!(
                        can_use_credential(state, expired, requires_dpop, dpop_verified),
                        oracle_credential(state, expired, requires_dpop, dpop_verified),
                        "state={state} expired={expired} requires_dpop={requires_dpop} \
                         dpop_verified={dpop_verified}"
                    );
                }
            }
        }
    }
}

#[test]
fn law4_credential_fail_closed_and_dpop_bound() {
    for state in 0..=u8::MAX {
        for expired in BOOLS {
            for requires_dpop in BOOLS {
                for dpop_verified in BOOLS {
                    let got = can_use_credential(state, expired, requires_dpop, dpop_verified);
                    // Revocation monotonicity: revoked (1) and unknown (>= 2) never pass.
                    if state != CRED_ACTIVE {
                        assert!(!got, "state={state}");
                    }
                    // Expired credentials never pass.
                    if expired {
                        assert!(!got, "state={state} expired");
                    }
                    // DPoP binding: required but unverified never passes.
                    if requires_dpop && !dpop_verified {
                        assert!(!got, "state={state} dpop unverified");
                    }
                    // Active + unexpired + (DPoP not required or verified) passes.
                    if state == CRED_ACTIVE && !expired && (!requires_dpop || dpop_verified) {
                        assert!(got, "state={state} should pass");
                    }
                }
            }
        }
    }
    assert!(!can_use_credential(CRED_REVOKED, false, false, false));
    assert!(!can_use_credential(CRED_REVOKED, false, true, true));
    assert!(can_use_credential(CRED_ACTIVE, false, false, false));
    assert!(can_use_credential(CRED_ACTIVE, false, true, true));
    assert!(!can_use_credential(CRED_ACTIVE, false, true, false));
    assert!(!can_use_credential(CRED_ACTIVE, true, false, false));
}
