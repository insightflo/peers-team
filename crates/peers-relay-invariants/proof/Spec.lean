module
prelude
public import Init.Data.Nat.Basic
public import Trusted.MirSemantics

@[expose] public section

namespace Spec

open Trusted.MirAst Trusted.MirSemantics

/-- `2^64` unsigned 64-bit scalar modulus. -/
def U64_MOD : Nat := Nat.pow 2 64

/-- `2^64 - 1`, maximum representable `u64` value (exhausted AEAD nonce sentinel). -/
def U64_MAX : Nat := 18446744073709551615

/-- `2^53 - 1`, maximum IEEE-754 safe integer for Doriterm v1.9 `PAIR_SLOT` `expiresAt`. -/
def MAX_SAFE_INTEGER : Nat := 9007199254740991

/-- Canonical `u8` scalar value encoded in Anneal's 128-bit MIR representation. -/
def u8Val (n : Nat) : Val :=
  .scalar ⟨.i8, false, BitVec.ofNat 128 n⟩

/-- Canonical `u64` scalar value encoded in Anneal's 128-bit MIR representation. -/
def u64Val (n : Nat) : Val :=
  .scalar ⟨.i64, false, BitVec.ofNat 128 n⟩

/-- Normal return of a boolean value with empty caller memory. -/
def retBool (b : Bool) : TerminalOut :=
  .returned ⟨.bool b, ⟨[]⟩⟩

/-- Normal return of a `u8` scalar value with empty caller memory. -/
def retU8 (n : Nat) : TerminalOut :=
  .returned ⟨u8Val n, ⟨[]⟩⟩

/-- Normal return of a `u64` scalar value with empty caller memory. -/
def retU64 (n : Nat) : TerminalOut :=
  .returned ⟨u64Val n, ⟨[]⟩⟩

/-- Independent range definition of uppercase Crockford Base32 (`[0-9A-HJKMNP-TV-Z]`).
Excludes ambiguous letters `I` (`73`), `L` (`76`), `O` (`79`), `U` (`85`), lowercase,
and all non-ASCII bytes (`>= 128`). -/
def isCrockfordByteSpec (b : Nat) : Bool :=
  (Nat.ble 48 b && Nat.ble b 57) ||
  (Nat.ble 65 b && Nat.ble b 72) ||
  (Nat.ble 74 b && Nat.ble b 75) ||
  (Nat.ble 77 b && Nat.ble b 78) ||
  (Nat.ble 80 b && Nat.ble b 84) ||
  (Nat.ble 86 b && Nat.ble b 90)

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

/-- Independent behavioral and security laws for `peers-relay-invariants`:
0. Body identity bindings (anti-swap guard on `bodies[0..=7]`).
1. Law 1 (Crockford Base32 refinement): 64-bit bitset matches the independent
   32-symbol uppercase ASCII range spec across all 256 bytes, excluding `I/L/O/U`,
   lowercase ASCII, and non-ASCII bytes.
2. Law 2 (Mux framing trichotomy): every `u64` raw frame length classifies into
   `< 5` (`TooShort = 1`), `5..=1_048_576` (`OK = 0`), or `> 1_048_576` (`TooLarge = 2`).
3. Law 3 (Mux payload conservation & zero-underflow): valid frame lengths satisfy
   `payload + 5 = raw_len ∧ payload ≤ 1_048_571`; out-of-range lengths return `0`.
4. Law 4 (Anti-nested-batch DoS): `MSG_BATCH (8)` is never admitted inside a batch;
   out-of-range inner lengths return `BadLen (1)`; valid non-batch frames return `OK (0)`.
5. Law 5 (Sealed E2EE 1 MiB wire ceiling): accepted plaintexts (`≤ 1_048_507`) produce
   wire length `plain + 22` strictly within `[22, 1_048_576]`; oversized plaintexts fail closed (`0`).
6. Law 6 (AEAD nonce monotonicity & anti-wraparound): every `c < 2^64 - 1` advances strictly
   to `c + 1 > c` (never wraps to `0`); `c = 2^64 - 1` saturates at `2^64 - 1` to signal rekey.
7. Law 7 (4-stage E2EE frame integrity): enforces exact `(stage, kind, len)` binding for
   `ClientHello (33)`, `HostHello (97)`, and Poly1305 encrypted frames (`[17, 1_048_571]`),
   rejecting unknown stages, mismatched kinds, truncated tags (`< 17`), and oversized payloads.
8. Law 8 (`PAIR_SLOT` length & IEEE-754 `MAX_SAFE_INTEGER` expiry guard): exact classification
   of `Clear (0)`, `TooShort (1..=2)`, `RegisterUnsigned (35)`, `RegisterSigned (107 ∧ exp ≤ 2^53-1)`,
   and fail-closed `Malformed` whenever `exp > 2^53 - 1` or length is invalid. -/
noncomputable def invariants (program : Program) : Prop :=
  (∃ b0 : Body, Trusted.MirSemantics.getElem? program.bodies 0 = some b0 ∧
      b0.identity = "rust-path-v1::is_crockford_char") ∧
  (∃ b1 : Body, Trusted.MirSemantics.getElem? program.bodies 1 = some b1 ∧
      b1.identity = "rust-path-v1::classify_mux_frame_len") ∧
  (∃ b2 : Body, Trusted.MirSemantics.getElem? program.bodies 2 = some b2 ∧
      b2.identity = "rust-path-v1::mux_payload_len") ∧
  (∃ b3 : Body, Trusted.MirSemantics.getElem? program.bodies 3 = some b3 ∧
      b3.identity = "rust-path-v1::classify_batch_inner") ∧
  (∃ b4 : Body, Trusted.MirSemantics.getElem? program.bodies 4 = some b4 ∧
      b4.identity = "rust-path-v1::sealed_tunnel_frame_len") ∧
  (∃ b5 : Body, Trusted.MirSemantics.getElem? program.bodies 5 = some b5 ∧
      b5.identity = "rust-path-v1::next_aead_nonce") ∧
  (∃ b6 : Body, Trusted.MirSemantics.getElem? program.bodies 6 = some b6 ∧
      b6.identity = "rust-path-v1::is_valid_tunnel_frame") ∧
  (∃ b7 : Body, Trusted.MirSemantics.getElem? program.bodies 7 = some b7 ∧
      b7.identity = "rust-path-v1::classify_pair_slot_header") ∧
  -- Law 1: Exact Crockford Base32 refinement across all 256 u8 bytes + explicit exclusions
  (∀ b : Nat, b < 256 →
    returnsTotal (entryProgForBody program 0) [u8Val b] (retBool (isCrockfordByteSpec b)) ∧
    ((b = 73 ∨ b = 76 ∨ b = 79 ∨ b = 85 ∨ (97 ≤ b ∧ b ≤ 122) ∨ 128 ≤ b) →
      returnsTotal (entryProgForBody program 0) [u8Val b] (retBool false))) ∧
  -- Law 2: Mux frame length 3-way trichotomy across all 2^64 u64 values
  (∀ raw : Nat, raw < U64_MOD →
    (raw < 5 →
      returnsTotal (entryProgForBody program 1) [u64Val raw] (retU8 1)) ∧
    ((5 ≤ raw ∧ raw ≤ 1048576) →
      returnsTotal (entryProgForBody program 1) [u64Val raw] (retU8 0)) ∧
    (1048576 < raw →
      returnsTotal (entryProgForBody program 1) [u64Val raw] (retU8 2))) ∧
  -- Law 3: Mux payload length conservation & zero-underflow across all 2^64 u64 values
  (∀ raw : Nat, raw < U64_MOD →
    ((5 ≤ raw ∧ raw ≤ 1048576) →
      returnsTotalPred (entryProgForBody program 2) [u64Val raw]
        (fun out => ∃ p : Nat, out = retU64 p ∧ p + 5 = raw ∧ p ≤ 1048571)) ∧
    ((raw < 5 ∨ 1048576 < raw) →
      returnsTotal (entryProgForBody program 2) [u64Val raw] (retU64 0))) ∧
  -- Law 4: Anti-nested-batch DoS & inner-frame length guard across all u8 × u64
  (∀ ty len : Nat, ty < 256 → len < U64_MOD →
    ((len < 5 ∨ 1048576 < len) →
      returnsTotal (entryProgForBody program 3) [u8Val ty, u64Val len] (retU8 1)) ∧
    ((5 ≤ len ∧ len ≤ 1048576 ∧ ty = 8) →
      returnsTotal (entryProgForBody program 3) [u8Val ty, u64Val len] (retU8 2)) ∧
    ((5 ≤ len ∧ len ≤ 1048576 ∧ ty ≠ 8) →
      returnsTotal (entryProgForBody program 3) [u8Val ty, u64Val len] (retU8 0))) ∧
  -- Law 5: Sealed E2EE tunnel frame 1 MiB wire ceiling & fail-closed oversize across all 2^64 u64
  (∀ plain : Nat, plain < U64_MOD →
    (plain ≤ 1048507 →
      returnsTotalPred (entryProgForBody program 4) [u64Val plain]
        (fun out => ∃ w : Nat, out = retU64 w ∧ w = plain + 22 ∧ 22 ≤ w ∧ w ≤ 1048576)) ∧
    (1048507 < plain →
      returnsTotal (entryProgForBody program 4) [u64Val plain] (retU64 0))) ∧
  -- Law 6: ChaCha20-Poly1305 AEAD nonce strict monotonicity & zero wraparound across all 2^64 u64
  (∀ c : Nat, c < U64_MOD →
    (c < U64_MAX →
      returnsTotalPred (entryProgForBody program 5) [u64Val c]
        (fun out => ∃ n : Nat, out = retU64 n ∧ n = c + 1 ∧ c < n ∧ n < U64_MOD)) ∧
    (c = U64_MAX →
      returnsTotal (entryProgForBody program 5) [u64Val c] (retU64 U64_MAX))) ∧
  -- Law 7: 4-stage E2EE handshake & Poly1305 ciphertext frame integrity across all u8 × u8 × u64
  (∀ stage kind len : Nat, stage < 256 → kind < 256 → len < U64_MOD →
    ((stage = 0 ∧ kind = 17 ∧ len = 33) →
      returnsTotal (entryProgForBody program 6) [u8Val stage, u8Val kind, u64Val len] (retBool true)) ∧
    ((stage = 0 ∧ (kind ≠ 17 ∨ len ≠ 33)) →
      returnsTotal (entryProgForBody program 6) [u8Val stage, u8Val kind, u64Val len] (retBool false)) ∧
    ((stage = 1 ∧ kind = 18 ∧ len = 97) →
      returnsTotal (entryProgForBody program 6) [u8Val stage, u8Val kind, u64Val len] (retBool true)) ∧
    ((stage = 1 ∧ (kind ≠ 18 ∨ len ≠ 97)) →
      returnsTotal (entryProgForBody program 6) [u8Val stage, u8Val kind, u64Val len] (retBool false)) ∧
    ((stage = 2 ∧ kind = 19 ∧ 17 ≤ len ∧ len ≤ 1048571) →
      returnsTotal (entryProgForBody program 6) [u8Val stage, u8Val kind, u64Val len] (retBool true)) ∧
    ((stage = 2 ∧ (kind ≠ 19 ∨ len < 17 ∨ 1048571 < len)) →
      returnsTotal (entryProgForBody program 6) [u8Val stage, u8Val kind, u64Val len] (retBool false)) ∧
    ((stage = 3 ∧ kind = 20 ∧ 17 ≤ len ∧ len ≤ 1048571) →
      returnsTotal (entryProgForBody program 6) [u8Val stage, u8Val kind, u64Val len] (retBool true)) ∧
    ((stage = 3 ∧ (kind ≠ 20 ∨ len < 17 ∨ 1048571 < len)) →
      returnsTotal (entryProgForBody program 6) [u8Val stage, u8Val kind, u64Val len] (retBool false)) ∧
    (4 ≤ stage →
      returnsTotal (entryProgForBody program 6) [u8Val stage, u8Val kind, u64Val len] (retBool false))) ∧
  -- Law 8: Doriterm v1.9 PAIR_SLOT classification & IEEE-754 MAX_SAFE_INTEGER expiry guard
  (∀ len exp : Nat, len < U64_MOD → exp < U64_MOD →
    (len = 0 →
      returnsTotal (entryProgForBody program 7) [u64Val len, u64Val exp] (retU8 0)) ∧
    ((1 ≤ len ∧ len ≤ 2) →
      returnsTotal (entryProgForBody program 7) [u64Val len, u64Val exp] (retU8 1)) ∧
    (len = 35 →
      returnsTotal (entryProgForBody program 7) [u64Val len, u64Val exp] (retU8 2)) ∧
    ((len = 107 ∧ exp ≤ MAX_SAFE_INTEGER) →
      returnsTotal (entryProgForBody program 7) [u64Val len, u64Val exp] (retU8 3)) ∧
    ((len = 107 ∧ MAX_SAFE_INTEGER < exp) →
      returnsTotal (entryProgForBody program 7) [u64Val len, u64Val exp] (retU8 4)) ∧
    ((3 ≤ len ∧ len ≠ 35 ∧ len ≠ 107) →
      returnsTotal (entryProgForBody program 7) [u64Val len, u64Val exp] (retU8 4)))

/-- Whole-crate specification: all eight safe scalar functions accept all well-typed
scalar callers (`safety := True`) and satisfy all eight relay/E2EE protocol laws. -/
noncomputable def specs : Specs where
  safety := fun _ _ => True
  property := invariants

end Spec

end
