module
prelude
public import Expected
import Init.Data.Nat.Basic
import Init.Data.BitVec.BasicAux
import Anneal.MirWp
import Anneal.AiPcc
import Anneal.MirSymExec
import Anneal.PureLift.BvLin

namespace Proof

open Trusted.MirAst Trusted.MirSemantics Anneal.MirWp Anneal.MirSymExec
open Anneal.MirTotal Anneal.PureLift.BvLin
open Anneal.AiPcc.AutoProve

/-! ## Generic Reflective Helpers -/

private theorem nat_lt_256_toNat (n : Nat) (hn : n < 256) :
    (BitVec.ofNat 128 n).toNat < intWidthModulus .i8 := by
  rw [bv_toNat_ofNat]
  exact Nat.lt_of_le_of_lt (Nat.mod_le _ _) hn

private theorem valid_u8_1 (body : Body)
    (hSig : (body.locals.drop 1).take body.argumentCount = [.int .i8 false])
    {n : Nat} (hn : n < 256) :
    ValidEntryArgs body [Spec.u8Val n] := by
  unfold ValidEntryArgs
  rw [hSig]
  exact checkArgsMatch_cons_iff.mpr
    ⟨Spec.u8Val n, [], rfl, checkVal_scalar_of_toNat_lt (nat_lt_256_toNat n hn), rfl⟩

private theorem valid_u8_bool (body : Body)
    (hSig : (body.locals.drop 1).take body.argumentCount =
      [.int .i8 false, .bool])
    {a : Nat} (ha : a < 256) (flag : Bool) :
    ValidEntryArgs body [Spec.u8Val a, .bool flag] := by
  unfold ValidEntryArgs
  rw [hSig]
  refine checkArgsMatch_cons_iff.mpr
    ⟨Spec.u8Val a, [.bool flag], rfl,
      checkVal_scalar_of_toNat_lt (nat_lt_256_toNat a ha), ?_⟩
  exact checkArgsMatch_cons_iff.mpr
    ⟨.bool flag, [], rfl, checkVal_bool_iff.mpr ⟨flag, rfl⟩, rfl⟩

private theorem valid_u8_bool3 (body : Body)
    (hSig : (body.locals.drop 1).take body.argumentCount =
      [.int .i8 false, .bool, .bool, .bool])
    {a : Nat} (ha : a < 256) (f1 f2 f3 : Bool) :
    ValidEntryArgs body [Spec.u8Val a, .bool f1, .bool f2, .bool f3] := by
  unfold ValidEntryArgs
  rw [hSig]
  refine checkArgsMatch_cons_iff.mpr
    ⟨Spec.u8Val a, [.bool f1, .bool f2, .bool f3], rfl,
      checkVal_scalar_of_toNat_lt (nat_lt_256_toNat a ha), ?_⟩
  refine checkArgsMatch_cons_iff.mpr
    ⟨.bool f1, [.bool f2, .bool f3], rfl, checkVal_bool_iff.mpr ⟨f1, rfl⟩, ?_⟩
  refine checkArgsMatch_cons_iff.mpr
    ⟨.bool f2, [.bool f3], rfl, checkVal_bool_iff.mpr ⟨f2, rfl⟩, ?_⟩
  exact checkArgsMatch_cons_iff.mpr
    ⟨.bool f3, [], rfl, checkVal_bool_iff.mpr ⟨f3, rfl⟩, rfl⟩

private noncomputable def isRetBool (r : SymRes) (expected : Bool) : Bool :=
  match r with
  | .ret (.conc (.bool b)) => b == expected
  | _ => false

private theorem isRetBool_sound {r : SymRes} {expected : Bool}
    (h : isRetBool r expected = true) : r = .ret (.conc (.bool expected)) := by
  cases r with
  | step _ => cases h
  | stuck => cases h
  | ret v =>
    cases v with
    | conc c =>
      cases c with
      | bool b =>
        dsimp only [isRetBool] at h
        cases b <;> cases expected <;> first | rfl | cases h
      | _ => cases h
    | _ => cases h

private noncomputable def u8Env (n : Nat) : SymEnv :=
  fun _ => Spec.u8Val n

private theorem checkAll4 (f : Nat → Bool)
    (h0 : natAllFrom 0 64 f = true)
    (h1 : natAllFrom 64 64 f = true)
    (h2 : natAllFrom 128 64 f = true)
    (h3 : natAllFrom 192 64 f = true)
    {n : Nat} (hn : n < 256) : f n = true := by
  cases Nat.lt_or_ge n 128 with
  | inl h128 =>
    cases Nat.lt_or_ge n 64 with
    | inl h64 => exact natAllFrom_sound h0 (Nat.zero_le n) h64
    | inr h64 => exact natAllFrom_sound h1 h64 h128
  | inr h128 =>
    cases Nat.lt_or_ge n 192 with
    | inl h192 => exact natAllFrom_sound h2 h128 h192
    | inr h192 => exact natAllFrom_sound h3 h192 hn

/-! ## Body 0 (`can_manage_access`) -/

private noncomputable def checkManage (s : Nat) : Bool :=
  isRetBool
    (symRunSteps Captured.body_0 40 (symEntry Captured.body_0 [.conc (Spec.u8Val s)]))
    (Nat.beq s 1 || Nat.beq s 2)

private theorem checkManage_0 : natAllFrom 0 64 (checkManage) = true := rfl
private theorem checkManage_64 : natAllFrom 64 64 (checkManage) = true := rfl
private theorem checkManage_128 : natAllFrom 128 64 (checkManage) = true := rfl
private theorem checkManage_192 : natAllFrom 192 64 (checkManage) = true := rfl

private theorem exactManage (s : Nat) (hs : s < 256) :
    Spec.returnsTotal (entryProgForBody Captured.program 0) [Spec.u8Val s]
      (Spec.retBool (Nat.beq s 1 || Nat.beq s 2)) := by
  have hRun := isRetBool_sound
    (checkAll4 checkManage checkManage_0 checkManage_64 checkManage_128 checkManage_192 hs)
  have hValid := valid_u8_1 Captured.body_0 rfl hs
  have hB := symRunSteps_entry_behavior (p := Captured.program) (defId := 0)
    (args := [.conc (Spec.u8Val s)]) rfl rfl (u8Env 0) hValid hRun
  exact ⟨hB.2.2.2.2, hB.2.2.2.1, hB.2.2.1⟩

/-! ## Body 1 (`can_enable_require_sign_in`) -/

private noncomputable def checkEnable (s : Nat) : Bool :=
  isRetBool
    (symRunSteps Captured.body_1 40 (symEntry Captured.body_1 [.conc (Spec.u8Val s)]))
    (Nat.beq s 1 || Nat.beq s 2)

private theorem checkEnable_0 : natAllFrom 0 64 (checkEnable) = true := rfl
private theorem checkEnable_64 : natAllFrom 64 64 (checkEnable) = true := rfl
private theorem checkEnable_128 : natAllFrom 128 64 (checkEnable) = true := rfl
private theorem checkEnable_192 : natAllFrom 192 64 (checkEnable) = true := rfl

private theorem exactEnable (s : Nat) (hs : s < 256) :
    Spec.returnsTotal (entryProgForBody Captured.program 1) [Spec.u8Val s]
      (Spec.retBool (Nat.beq s 1 || Nat.beq s 2)) := by
  have hRun := isRetBool_sound
    (checkAll4 checkEnable checkEnable_0 checkEnable_64 checkEnable_128 checkEnable_192 hs)
  have hValid := valid_u8_1 Captured.body_1 rfl hs
  have hB := symRunSteps_entry_behavior (p := Captured.program) (defId := 1)
    (args := [.conc (Spec.u8Val s)]) rfl rfl (u8Env 0) hValid hRun
  exact ⟨hB.2.2.2.2, hB.2.2.2.1, hB.2.2.1⟩

private theorem manageExpected_false {k : Nat} (h : k = 0 ∨ 3 ≤ k) :
    (Nat.beq k 1 || Nat.beq k 2) = false := by
  cases k with
  | zero => rfl
  | succ k1 =>
    cases k1 with
    | zero =>
      cases h with
      | inl h0 => exact absurd h0 (by decide)
      | inr h3 => exact absurd h3 (by decide)
    | succ k2 =>
      cases k2 with
      | zero =>
        cases h with
        | inl h0 => exact absurd h0 (by decide)
        | inr h3 => exact absurd h3 (by decide)
      | succ k3 => rfl

private theorem manageExpected_true {k : Nat} (h : k = 1 ∨ k = 2) :
    (Nat.beq k 1 || Nat.beq k 2) = true := by
  cases h with
  | inl h1 => subst h1; rfl
  | inr h2 => subst h2; rfl

-- Law 1: anonymous (0), machine (3) and unknown (>= 4) callers are always denied.
private theorem law1_non_owner_denied (k : Nat) (hk : k < 256) :
    (k = 0 ∨ 3 ≤ k) →
      Spec.returnsTotal (entryProgForBody Captured.program 0) [Spec.u8Val k]
        (Spec.retBool false) ∧
      Spec.returnsTotal (entryProgForBody Captured.program 1) [Spec.u8Val k]
        (Spec.retBool false) := by
  intro h
  have h0 := exactManage k hk
  have h1 := exactEnable k hk
  rw [manageExpected_false h] at h0
  rw [manageExpected_false h] at h1
  exact ⟨h0, h1⟩

-- Law 2: authenticated human owners (1, 2) are always allowed.
private theorem law2_owner_allowed (k : Nat) (hk : k < 256) :
    (k = 1 ∨ k = 2) →
      Spec.returnsTotal (entryProgForBody Captured.program 0) [Spec.u8Val k]
        (Spec.retBool true) ∧
      Spec.returnsTotal (entryProgForBody Captured.program 1) [Spec.u8Val k]
        (Spec.retBool true) := by
  intro h
  have h0 := exactManage k hk
  have h1 := exactEnable k hk
  rw [manageExpected_true h] at h0
  rw [manageExpected_true h] at h1
  exact ⟨h0, h1⟩

/-! ## Body 2 (`can_consume_pairing_code`) -/

private noncomputable def checkPair (e : Bool) (s : Nat) : Bool :=
  isRetBool
    (symRunSteps Captured.body_2 40
      (symEntry Captured.body_2 [.conc (Spec.u8Val s), .conc (.bool e)]))
    (Nat.beq s 0 && !e)

private theorem checkPairFalse_0 : natAllFrom 0 64 (checkPair false) = true := rfl
private theorem checkPairFalse_64 : natAllFrom 64 64 (checkPair false) = true := rfl
private theorem checkPairFalse_128 : natAllFrom 128 64 (checkPair false) = true := rfl
private theorem checkPairFalse_192 : natAllFrom 192 64 (checkPair false) = true := rfl
private theorem checkPairTrue_0 : natAllFrom 0 64 (checkPair true) = true := rfl
private theorem checkPairTrue_64 : natAllFrom 64 64 (checkPair true) = true := rfl
private theorem checkPairTrue_128 : natAllFrom 128 64 (checkPair true) = true := rfl
private theorem checkPairTrue_192 : natAllFrom 192 64 (checkPair true) = true := rfl

private theorem exactPair (p : Nat) (e : Bool) (hp : p < 256) :
    Spec.returnsTotal (entryProgForBody Captured.program 2)
      [Spec.u8Val p, .bool e] (Spec.retBool (Nat.beq p 0 && !e)) := by
  have hChk : checkPair e p = true := by
    cases e with
    | false =>
      exact checkAll4 (checkPair false)
        checkPairFalse_0 checkPairFalse_64 checkPairFalse_128 checkPairFalse_192 hp
    | true =>
      exact checkAll4 (checkPair true)
        checkPairTrue_0 checkPairTrue_64 checkPairTrue_128 checkPairTrue_192 hp
  have hRun := isRetBool_sound hChk
  have hValid := valid_u8_bool Captured.body_2 rfl hp e
  have hB := symRunSteps_entry_behavior (p := Captured.program) (defId := 2)
    (args := [.conc (Spec.u8Val p), .conc (.bool e)]) rfl rfl (u8Env 0) hValid hRun
  exact ⟨hB.2.2.2.2, hB.2.2.2.1, hB.2.2.1⟩

private theorem pairExpected_false {p : Nat} {e : Bool} (h : 1 ≤ p ∨ e = true) :
    (Nat.beq p 0 && !e) = false := by
  cases p with
  | zero =>
    cases h with
    | inl h1 => exact absurd h1 (by decide)
    | inr he => subst he; rfl
  | succ p1 => rfl

private theorem pairExpected_true {e : Bool} (he : e = false) :
    (Nat.beq 0 0 && !e) = true := by
  subst he
  rfl

-- Law 3: single-use + expiry + closed-domain pairing code consumption.
private theorem law3_pairing_code (p : Nat) (e : Bool) (hp : p < 256) :
    (1 ≤ p →
      Spec.returnsTotal (entryProgForBody Captured.program 2)
        [Spec.u8Val p, .bool e] (Spec.retBool false)) ∧
    (e = true →
      Spec.returnsTotal (entryProgForBody Captured.program 2)
        [Spec.u8Val p, .bool e] (Spec.retBool false)) ∧
    ((p = 0 ∧ e = false) →
      Spec.returnsTotal (entryProgForBody Captured.program 2)
        [Spec.u8Val p, .bool e] (Spec.retBool true)) := by
  have hExact := exactPair p e hp
  refine ⟨?_, ?_, ?_⟩
  · intro h
    have hv := pairExpected_false (e := e) (Or.inl h)
    rw [hv] at hExact
    exact hExact
  · intro h
    have hv := pairExpected_false (p := p) (Or.inr h)
    rw [hv] at hExact
    exact hExact
  · intro h
    cases h with
    | intro hp0 he =>
      subst hp0
      have hv := pairExpected_true he
      rw [hv] at hExact
      exact hExact

/-! ## Body 3 (`can_use_credential`) -/

private noncomputable def checkCred (e r v : Bool) (s : Nat) : Bool :=
  isRetBool
    (symRunSteps Captured.body_3 64
      (symEntry Captured.body_3
        [.conc (Spec.u8Val s), .conc (.bool e), .conc (.bool r), .conc (.bool v)]))
    (Nat.beq s 0 && !e && (!r || v))

private theorem checkCredFFF_0 : natAllFrom 0 64 (checkCred false false false) = true := rfl
private theorem checkCredFFF_64 : natAllFrom 64 64 (checkCred false false false) = true := rfl
private theorem checkCredFFF_128 : natAllFrom 128 64 (checkCred false false false) = true := rfl
private theorem checkCredFFF_192 : natAllFrom 192 64 (checkCred false false false) = true := rfl

private theorem checkCredFFT_0 : natAllFrom 0 64 (checkCred false false true) = true := rfl
private theorem checkCredFFT_64 : natAllFrom 64 64 (checkCred false false true) = true := rfl
private theorem checkCredFFT_128 : natAllFrom 128 64 (checkCred false false true) = true := rfl
private theorem checkCredFFT_192 : natAllFrom 192 64 (checkCred false false true) = true := rfl

private theorem checkCredFTF_0 : natAllFrom 0 64 (checkCred false true false) = true := rfl
private theorem checkCredFTF_64 : natAllFrom 64 64 (checkCred false true false) = true := rfl
private theorem checkCredFTF_128 : natAllFrom 128 64 (checkCred false true false) = true := rfl
private theorem checkCredFTF_192 : natAllFrom 192 64 (checkCred false true false) = true := rfl

private theorem checkCredFTT_0 : natAllFrom 0 64 (checkCred false true true) = true := rfl
private theorem checkCredFTT_64 : natAllFrom 64 64 (checkCred false true true) = true := rfl
private theorem checkCredFTT_128 : natAllFrom 128 64 (checkCred false true true) = true := rfl
private theorem checkCredFTT_192 : natAllFrom 192 64 (checkCred false true true) = true := rfl

private theorem checkCredTFF_0 : natAllFrom 0 64 (checkCred true false false) = true := rfl
private theorem checkCredTFF_64 : natAllFrom 64 64 (checkCred true false false) = true := rfl
private theorem checkCredTFF_128 : natAllFrom 128 64 (checkCred true false false) = true := rfl
private theorem checkCredTFF_192 : natAllFrom 192 64 (checkCred true false false) = true := rfl

private theorem checkCredTFT_0 : natAllFrom 0 64 (checkCred true false true) = true := rfl
private theorem checkCredTFT_64 : natAllFrom 64 64 (checkCred true false true) = true := rfl
private theorem checkCredTFT_128 : natAllFrom 128 64 (checkCred true false true) = true := rfl
private theorem checkCredTFT_192 : natAllFrom 192 64 (checkCred true false true) = true := rfl

private theorem checkCredTTF_0 : natAllFrom 0 64 (checkCred true true false) = true := rfl
private theorem checkCredTTF_64 : natAllFrom 64 64 (checkCred true true false) = true := rfl
private theorem checkCredTTF_128 : natAllFrom 128 64 (checkCred true true false) = true := rfl
private theorem checkCredTTF_192 : natAllFrom 192 64 (checkCred true true false) = true := rfl

private theorem checkCredTTT_0 : natAllFrom 0 64 (checkCred true true true) = true := rfl
private theorem checkCredTTT_64 : natAllFrom 64 64 (checkCred true true true) = true := rfl
private theorem checkCredTTT_128 : natAllFrom 128 64 (checkCred true true true) = true := rfl
private theorem checkCredTTT_192 : natAllFrom 192 64 (checkCred true true true) = true := rfl

private theorem exactCred (s : Nat) (e r v : Bool) (hs : s < 256) :
    Spec.returnsTotal (entryProgForBody Captured.program 3)
      [Spec.u8Val s, .bool e, .bool r, .bool v]
      (Spec.retBool (Nat.beq s 0 && !e && (!r || v))) := by
  have hChk : checkCred e r v s = true := by
    cases e with
    | false =>
      cases r with
      | false =>
        cases v with
        | false =>
          exact checkAll4 (checkCred false false false)
            checkCredFFF_0 checkCredFFF_64 checkCredFFF_128 checkCredFFF_192 hs
        | true =>
          exact checkAll4 (checkCred false false true)
            checkCredFFT_0 checkCredFFT_64 checkCredFFT_128 checkCredFFT_192 hs
      | true =>
        cases v with
        | false =>
          exact checkAll4 (checkCred false true false)
            checkCredFTF_0 checkCredFTF_64 checkCredFTF_128 checkCredFTF_192 hs
        | true =>
          exact checkAll4 (checkCred false true true)
            checkCredFTT_0 checkCredFTT_64 checkCredFTT_128 checkCredFTT_192 hs
    | true =>
      cases r with
      | false =>
        cases v with
        | false =>
          exact checkAll4 (checkCred true false false)
            checkCredTFF_0 checkCredTFF_64 checkCredTFF_128 checkCredTFF_192 hs
        | true =>
          exact checkAll4 (checkCred true false true)
            checkCredTFT_0 checkCredTFT_64 checkCredTFT_128 checkCredTFT_192 hs
      | true =>
        cases v with
        | false =>
          exact checkAll4 (checkCred true true false)
            checkCredTTF_0 checkCredTTF_64 checkCredTTF_128 checkCredTTF_192 hs
        | true =>
          exact checkAll4 (checkCred true true true)
            checkCredTTT_0 checkCredTTT_64 checkCredTTT_128 checkCredTTT_192 hs
  have hRun := isRetBool_sound hChk
  have hValid := valid_u8_bool3 Captured.body_3 rfl hs e r v
  have hB := symRunSteps_entry_behavior (p := Captured.program) (defId := 3)
    (args := [.conc (Spec.u8Val s), .conc (.bool e), .conc (.bool r), .conc (.bool v)])
    rfl rfl (u8Env 0) hValid hRun
  exact ⟨hB.2.2.2.2, hB.2.2.2.1, hB.2.2.1⟩

private theorem credExpected_false {s : Nat} {e r v : Bool}
    (h : 1 ≤ s ∨ e = true ∨ (r = true ∧ v = false)) :
    (Nat.beq s 0 && !e && (!r || v)) = false := by
  cases s with
  | zero =>
    cases h with
    | inl h1 => exact absurd h1 (by decide)
    | inr h2 =>
      cases h2 with
      | inl he => subst he; rfl
      | inr hrv =>
        cases hrv with
        | intro hr hv =>
          subst hr
          subst hv
          cases e <;> rfl
  | succ s1 => rfl

private theorem credExpected_true {e r v : Bool} (he : e = false)
    (hrv : r = false ∨ v = true) :
    (Nat.beq 0 0 && !e && (!r || v)) = true := by
  subst he
  cases hrv with
  | inl hr => subst hr; rfl
  | inr hv => subst hv; cases r <;> rfl

-- Law 4: revocation monotonicity, expiry, and DPoP binding for credentials.
private theorem law4_credential (s : Nat) (e r v : Bool) (hs : s < 256) :
    (1 ≤ s →
      Spec.returnsTotal (entryProgForBody Captured.program 3)
        [Spec.u8Val s, .bool e, .bool r, .bool v] (Spec.retBool false)) ∧
    (e = true →
      Spec.returnsTotal (entryProgForBody Captured.program 3)
        [Spec.u8Val s, .bool e, .bool r, .bool v] (Spec.retBool false)) ∧
    ((r = true ∧ v = false) →
      Spec.returnsTotal (entryProgForBody Captured.program 3)
        [Spec.u8Val s, .bool e, .bool r, .bool v] (Spec.retBool false)) ∧
    ((s = 0 ∧ e = false ∧ (r = false ∨ v = true)) →
      Spec.returnsTotal (entryProgForBody Captured.program 3)
        [Spec.u8Val s, .bool e, .bool r, .bool v] (Spec.retBool true)) := by
  have hExact := exactCred s e r v hs
  refine ⟨?_, ?_, ?_, ?_⟩
  · intro h
    have hv := credExpected_false (e := e) (r := r) (v := v) (Or.inl h)
    rw [hv] at hExact
    exact hExact
  · intro h
    have hv := credExpected_false (s := s) (r := r) (v := v) (Or.inr (Or.inl h))
    rw [hv] at hExact
    exact hExact
  · intro h
    have hv := credExpected_false (s := s) (e := e) (Or.inr (Or.inr h))
    rw [hv] at hExact
    exact hExact
  · intro h
    cases h with
    | intro hs0 hrest =>
      cases hrest with
      | intro he hrv =>
        subst hs0
        have hv := credExpected_true he hrv
        rw [hv] at hExact
        exact hExact

/-! ## Top-Level `CrateTheorem` Verification -/

public theorem verify : Expected.claim := by
  refine ⟨rfl, rfl, rfl, rfl, rfl, rfl, ?_, ?_⟩
  · intro id body found
    cases id with
    | zero =>
      have hEq : Captured.body_0 = body := Option.some.inj found
      subst body
      exact bodyVerified_of_autoVerifyAcyclic found rfl rfl
    | succ id1 =>
      cases id1 with
      | zero =>
        have hEq : Captured.body_1 = body := Option.some.inj found
        subst body
        exact bodyVerified_of_autoVerifyAcyclic found rfl rfl
      | succ id2 =>
        cases id2 with
        | zero =>
          have hEq : Captured.body_2 = body := Option.some.inj found
          subst body
          exact bodyVerified_of_autoVerifyAcyclic found rfl rfl
        | succ id3 =>
          cases id3 with
          | zero =>
            have hEq : Captured.body_3 = body := Option.some.inj found
            subst body
            exact bodyVerified_of_autoVerifyAcyclic found rfl rfl
          | succ _ => cases found
  · refine ⟨⟨Captured.body_0, rfl, by decide⟩,
            ⟨Captured.body_1, rfl, by decide⟩,
            ⟨Captured.body_2, rfl, by decide⟩,
            ⟨Captured.body_3, rfl, by decide⟩,
            law1_non_owner_denied,
            law2_owner_allowed,
            law3_pairing_code,
            law4_credential⟩

end Proof
