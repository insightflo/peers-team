module
prelude
public import Init.Data.Nat.Basic
public import Trusted.MirSemantics

@[expose] public section

namespace Spec

open Trusted.MirAst Trusted.MirSemantics

/-- Canonical `u8` scalar value encoded in Anneal's 128-bit MIR representation. -/
def u8Val (n : Nat) : Val :=
  .scalar ⟨.i8, false, BitVec.ofNat 128 n⟩

/-- Normal return of a boolean value with empty caller memory. -/
def retBool (b : Bool) : TerminalOut :=
  .returned ⟨.bool b, ⟨[]⟩⟩

/-- Total correctness: well-formed, terminates, and produces exact outcome `expected`. -/
noncomputable def returnsTotal (entry : Program) (args : List Val)
    (expected : TerminalOut) : Prop :=
  let call : Query := { args := args }
  SatisfiesPost entry call (fun outcome => outcome = expected) ∧
    (¬ Diverges entry call) ∧ Behavior entry call expected

/-- Independent behavioral and safety laws for `teamd-access-invariants`:
1. Body identity bindings (anti-swap guard on `bodies[0..=3]`).
2. Law 1: Anonymous (`0`), machine (`3`) and unknown (`>= 4`) callers can NEVER manage
   access nor enable `require_sign_in` (self-lockout prevention).
3. Law 2: Authenticated human owners (`1` credential, `2` session) can manage access
   and enable `require_sign_in`.
4. Law 3: Pairing codes are single-use and expiring — never consumable when expired,
   consumed (`1`), revoked (`2`) or unknown (`>= 3`); an unexpired issued code (`0`) is.
5. Law 4: Credentials fail closed — revoked (`1`), unknown (`>= 2`), expired, or
   DPoP-bound with an unverified proof are ALWAYS rejected (revocation monotonicity +
   DPoP binding); active, unexpired credentials with a satisfied DPoP requirement succeed. -/
noncomputable def invariants (program : Program) : Prop :=
  (∃ b0 : Body, Trusted.MirSemantics.getElem? program.bodies 0 = some b0 ∧
      b0.identity = "rust-path-v1::can_manage_access") ∧
  (∃ b1 : Body, Trusted.MirSemantics.getElem? program.bodies 1 = some b1 ∧
      b1.identity = "rust-path-v1::can_enable_require_sign_in") ∧
  (∃ b2 : Body, Trusted.MirSemantics.getElem? program.bodies 2 = some b2 ∧
      b2.identity = "rust-path-v1::can_consume_pairing_code") ∧
  (∃ b3 : Body, Trusted.MirSemantics.getElem? program.bodies 3 = some b3 ∧
      b3.identity = "rust-path-v1::can_use_credential") ∧
  -- Law 1: non-owner callers (anonymous, machine, unknown) are always denied
  (∀ k : Nat, k < 256 → (k = 0 ∨ 3 ≤ k) →
    returnsTotal (entryProgForBody program 0) [u8Val k] (retBool false) ∧
    returnsTotal (entryProgForBody program 1) [u8Val k] (retBool false)) ∧
  -- Law 2: authenticated human owners (credential, session) are always allowed
  (∀ k : Nat, k < 256 → (k = 1 ∨ k = 2) →
    returnsTotal (entryProgForBody program 0) [u8Val k] (retBool true) ∧
    returnsTotal (entryProgForBody program 1) [u8Val k] (retBool true)) ∧
  -- Law 3: single-use + expiry + closed-domain pairing code consumption
  (∀ (p : Nat) (e : Bool), p < 256 →
    (1 ≤ p →
      returnsTotal (entryProgForBody program 2) [u8Val p, .bool e] (retBool false)) ∧
    (e = true →
      returnsTotal (entryProgForBody program 2) [u8Val p, .bool e] (retBool false)) ∧
    ((p = 0 ∧ e = false) →
      returnsTotal (entryProgForBody program 2) [u8Val p, .bool e] (retBool true))) ∧
  -- Law 4: revocation monotonicity, expiry, and DPoP binding for credentials
  (∀ (s : Nat) (e r v : Bool), s < 256 →
    (1 ≤ s →
      returnsTotal (entryProgForBody program 3)
        [u8Val s, .bool e, .bool r, .bool v] (retBool false)) ∧
    (e = true →
      returnsTotal (entryProgForBody program 3)
        [u8Val s, .bool e, .bool r, .bool v] (retBool false)) ∧
    ((r = true ∧ v = false) →
      returnsTotal (entryProgForBody program 3)
        [u8Val s, .bool e, .bool r, .bool v] (retBool false)) ∧
    ((s = 0 ∧ e = false ∧ (r = false ∨ v = true)) →
      returnsTotal (entryProgForBody program 3)
        [u8Val s, .bool e, .bool r, .bool v] (retBool true)))

/-- Whole-crate specification: all four safe functions accept all well-typed
scalar callers (`safety := True`) and satisfy all four access-control laws. -/
noncomputable def specs : Specs where
  safety := fun _ _ => True
  property := invariants

end Spec

end
