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

/-- Canonical signed `i64` scalar value encoded in Anneal's 128-bit MIR representation. -/
def i64Val (n : Nat) : Val :=
  .scalar ⟨.i64, true, BitVec.ofNat 128 n⟩

/-- Normal return of a boolean value with empty caller memory. -/
def retBool (b : Bool) : TerminalOut :=
  .returned ⟨.bool b, ⟨[]⟩⟩

/-- Normal return of an `i64` scalar value with empty caller memory. -/
def retI64 (n : Nat) : TerminalOut :=
  .returned ⟨i64Val n, ⟨[]⟩⟩

/-- Total correctness: well-formed, terminates, and produces exact outcome `expected`. -/
noncomputable def returnsTotal (entry : Program) (args : List Val)
    (expected : TerminalOut) : Prop :=
  let call : Query := { args := args }
  SatisfiesPost entry call (fun outcome => outcome = expected) ∧
    (¬ Diverges entry call) ∧ Behavior entry call expected

/-- Total correctness against an outcome predicate `P`. -/
noncomputable def returnsTotalPred (entry : Program) (args : List Val)
    (P : TerminalOut → Prop) : Prop :=
  let call : Query := { args := args }
  SatisfiesPost entry call P ∧
    (¬ Diverges entry call) ∧ ∃ out, Behavior entry call out ∧ P out

/-- Independent behavioral and safety laws for `teamd-invariants`:
1. Body identity bindings (anti-swap guard on `bodies[0..=2]`).
2. Law 1: Exact terminal-state classification (`done = 8`, `cancelled = 9`, `human_closed = 10`).
3. Law 2: Terminal-state immutability — no terminal state can transition to any state.
4. Law 3: Irreflexivity — no state can self-transition (`src == dst` always false).
5. Law 4: Verification gate (anti-bypass) — `src -> done (8)` succeeds iff `src == verified (5)`.
6. Law 5: Closed valid-state domain — invalid/terminal sources (`>= 8`) and unknown targets (`>= 11`) are rejected.
7. Law 6: Human-override escape hatch — every non-terminal valid state (`0..=7`) can transition to `cancelled (9)` and `human_closed (10)`.
8. Law 7: Active lease TTL bounds (`[600_000, 3_600_000]`), explore < coding lease ordering, and zero TTL for all non-leased / terminal / unknown states. -/
noncomputable def invariants (program : Program) : Prop :=
  (∃ b0 : Body, Trusted.MirSemantics.getElem? program.bodies 0 = some b0 ∧
      b0.identity = "rust-path-v1::is_terminal_code") ∧
  (∃ b1 : Body, Trusted.MirSemantics.getElem? program.bodies 1 = some b1 ∧
      b1.identity = "rust-path-v1::can_transition_code") ∧
  (∃ b2 : Body, Trusted.MirSemantics.getElem? program.bodies 2 = some b2 ∧
      b2.identity = "rust-path-v1::lease_ttl_ms") ∧
  -- Law 1: Exact terminal-state classification across all 256 u8 codes
  (∀ s : Nat, s < 256 →
    returnsTotal (entryProgForBody program 0) [u8Val s]
      (retBool (Nat.beq s 8 || Nat.beq s 9 || Nat.beq s 10))) ∧
  -- Law 2: Terminal states (8, 9, 10) never transition to any destination
  (∀ src dst : Nat, src < 256 → dst < 256 →
    (src = 8 ∨ src = 9 ∨ src = 10) →
    returnsTotal (entryProgForBody program 1) [u8Val src, u8Val dst] (retBool false)) ∧
  -- Law 3: Irreflexivity (no self-loops across all 256 u8 codes)
  (∀ s : Nat, s < 256 →
    returnsTotal (entryProgForBody program 1) [u8Val s, u8Val s] (retBool false)) ∧
  -- Law 4: Anti-bypass verification gate — only `verified (5)` may reach `done (8)`
  (∀ src : Nat, src < 256 →
    returnsTotal (entryProgForBody program 1) [u8Val src, u8Val 8] (retBool (Nat.beq src 5))) ∧
  -- Law 5: Closed valid-state domain (`src >= 8` or `dst >= 11` always rejected)
  (∀ src dst : Nat, src < 256 → dst < 256 →
    (8 ≤ src ∨ 11 ≤ dst) →
    returnsTotal (entryProgForBody program 1) [u8Val src, u8Val dst] (retBool false)) ∧
  -- Law 6: Human-override escape hatch for every active/waiting state (`0..=7`)
  (∀ src : Nat, src < 8 →
    returnsTotal (entryProgForBody program 1) [u8Val src, u8Val 9] (retBool true) ∧
    returnsTotal (entryProgForBody program 1) [u8Val src, u8Val 10] (retBool true)) ∧
  -- Law 7: Active lease TTL bounds, explore < coding, and non-leased/terminal zeroing
  (∀ (s : Nat) (isExplore : Bool), s < 256 →
    ((1 ≤ s ∧ s ≤ 4) →
      returnsTotalPred (entryProgForBody program 2) [u8Val s, .bool isExplore]
        (fun out => ∃ ttl : Nat, out = retI64 ttl ∧ 600000 ≤ ttl ∧ ttl ≤ 3600000)) ∧
    (s = 3 →
      returnsTotal (entryProgForBody program 2) [u8Val 3, .bool isExplore]
        (retI64 (if isExplore then 600000 else 3600000))) ∧
    ((s = 0 ∨ 5 ≤ s) →
      returnsTotal (entryProgForBody program 2) [u8Val s, .bool isExplore]
        (retI64 0)))

/-- Whole-crate specification: all three safe functions accept all well-typed
scalar callers (`safety := True`) and satisfy all seven state-machine laws. -/
noncomputable def specs : Specs where
  safety := fun _ _ => True
  property := invariants

end Spec

end
