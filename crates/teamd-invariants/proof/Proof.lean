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

private theorem truncateBitsComp_u8_of_lt (n : Nat) (hn : n < 256) :
    truncateBitsComp .i8 (BitVec.ofNat 128 n) = BitVec.ofNat 128 n := by
  rw [truncateBitsComp_eq]
  exact truncateBits_of_toNat_lt (nat_lt_256_toNat n hn)

private theorem nat_lt_of_blt_eq_true {a b : Nat} (h : Nat.blt a b = true) : a < b :=
  Nat.lt_of_succ_le (Nat.le_of_ble_eq_true h)

private theorem valid_u8_1 (body : Body)
    (hSig : (body.locals.drop 1).take body.argumentCount = [.int .i8 false])
    {n : Nat} (hn : n < 256) :
    ValidEntryArgs body [Spec.u8Val n] := by
  unfold ValidEntryArgs
  rw [hSig]
  exact checkArgsMatch_cons_iff.mpr
    ⟨Spec.u8Val n, [], rfl, checkVal_scalar_of_toNat_lt (nat_lt_256_toNat n hn), rfl⟩

private theorem valid_u8_2 (body : Body)
    (hSig : (body.locals.drop 1).take body.argumentCount =
      [.int .i8 false, .int .i8 false])
    {a b : Nat} (ha : a < 256) (hb : b < 256) :
    ValidEntryArgs body [Spec.u8Val a, Spec.u8Val b] := by
  unfold ValidEntryArgs
  rw [hSig]
  refine checkArgsMatch_cons_iff.mpr
    ⟨Spec.u8Val a, [Spec.u8Val b], rfl,
      checkVal_scalar_of_toNat_lt (nat_lt_256_toNat a ha), ?_⟩
  exact checkArgsMatch_cons_iff.mpr
    ⟨Spec.u8Val b, [], rfl, checkVal_scalar_of_toNat_lt (nat_lt_256_toNat b hb), rfl⟩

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

private theorem returnsTotalPred_of_returnsTotal {entry : Program}
    {args : List Val} {out : TerminalOut} {P : TerminalOut → Prop}
    (hRet : Spec.returnsTotal entry args out) (hP : P out) :
    Spec.returnsTotalPred entry args P := by
  refine ⟨⟨hRet.1.1, fun o hBeh => ?_⟩, hRet.2.1, out, hRet.2.2, hP⟩
  have hEq : o = out := hRet.1.2 o hBeh
  rw [hEq]
  exact hP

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

private noncomputable def isRetI64 (r : SymRes) (expected : Nat) : Bool :=
  match r with
  | .ret (.conc (.scalar ⟨.i64, true, bits⟩)) => Nat.beq bits.toNat expected
  | _ => false

private theorem isRetI64_sound {r : SymRes} {expected : Nat}
    (h : isRetI64 r expected = true) :
    r = .ret (.conc (Spec.i64Val expected)) := by
  cases r with
  | step _ => cases h
  | stuck => cases h
  | ret v =>
    cases v with
    | conc c =>
      cases c with
      | scalar sv =>
        cases sv with
        | mk w s bits =>
          cases w with
          | i64 =>
            cases s with
            | true =>
              dsimp only [isRetI64] at h
              have hEq : bits.toNat = expected := Nat.eq_of_beq_eq_true h
              have hBv : bits = BitVec.ofNat 128 expected := by
                rw [← hEq]
                exact (bv_ofNat_toNat bits).symm
              rw [hBv]
              rfl
            | false => cases h
          | _ => cases h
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

private theorem checkAll16 (f : Nat → Bool)
    (h0  : natAllFrom   0 16 f = true) (h1  : natAllFrom  16 16 f = true)
    (h2  : natAllFrom  32 16 f = true) (h3  : natAllFrom  48 16 f = true)
    (h4  : natAllFrom  64 16 f = true) (h5  : natAllFrom  80 16 f = true)
    (h6  : natAllFrom  96 16 f = true) (h7  : natAllFrom 112 16 f = true)
    (h8  : natAllFrom 128 16 f = true) (h9  : natAllFrom 144 16 f = true)
    (h10 : natAllFrom 160 16 f = true) (h11 : natAllFrom 176 16 f = true)
    (h12 : natAllFrom 192 16 f = true) (h13 : natAllFrom 208 16 f = true)
    (h14 : natAllFrom 224 16 f = true) (h15 : natAllFrom 240 16 f = true)
    {n : Nat} (hn : n < 256) : f n = true := by
  cases Nat.lt_or_ge n 128 with
  | inl h128 =>
    cases Nat.lt_or_ge n 64 with
    | inl h64 =>
      cases Nat.lt_or_ge n 32 with
      | inl h32 =>
        cases Nat.lt_or_ge n 16 with
        | inl h16 => exact natAllFrom_sound h0 (Nat.zero_le n) h16
        | inr h16 => exact natAllFrom_sound h1 h16 h32
      | inr h32 =>
        cases Nat.lt_or_ge n 48 with
        | inl h48 => exact natAllFrom_sound h2 h32 h48
        | inr h48 => exact natAllFrom_sound h3 h48 h64
    | inr h64 =>
      cases Nat.lt_or_ge n 96 with
      | inl h96 =>
        cases Nat.lt_or_ge n 80 with
        | inl h80 => exact natAllFrom_sound h4 h64 h80
        | inr h80 => exact natAllFrom_sound h5 h80 h96
      | inr h96 =>
        cases Nat.lt_or_ge n 112 with
        | inl h112 => exact natAllFrom_sound h6 h96 h112
        | inr h112 => exact natAllFrom_sound h7 h112 h128
  | inr h128 =>
    cases Nat.lt_or_ge n 192 with
    | inl h192 =>
      cases Nat.lt_or_ge n 160 with
      | inl h160 =>
        cases Nat.lt_or_ge n 144 with
        | inl h144 => exact natAllFrom_sound h8 h128 h144
        | inr h144 => exact natAllFrom_sound h9 h144 h160
      | inr h160 =>
        cases Nat.lt_or_ge n 176 with
        | inl h176 => exact natAllFrom_sound h10 h160 h176
        | inr h176 => exact natAllFrom_sound h11 h176 h192
    | inr h192 =>
      cases Nat.lt_or_ge n 224 with
      | inl h224 =>
        cases Nat.lt_or_ge n 208 with
        | inl h208 => exact natAllFrom_sound h12 h192 h208
        | inr h208 => exact natAllFrom_sound h13 h208 h224
      | inr h224 =>
        cases Nat.lt_or_ge n 240 with
        | inl h240 => exact natAllFrom_sound h14 h224 h240
        | inr h240 => exact natAllFrom_sound h15 h240 hn

/-! ## Body 0 (`is_terminal_code`) -/

private noncomputable def checkTerm (s : Nat) : Bool :=
  isRetBool
    (symRunSteps Captured.body_0 16 (symEntry Captured.body_0 [.conc (Spec.u8Val s)]))
    (Nat.beq s 8 || Nat.beq s 9 || Nat.beq s 10)

private theorem checkTerm_0 : natAllFrom 0 64 checkTerm = true := rfl
private theorem checkTerm_64 : natAllFrom 64 64 checkTerm = true := rfl
private theorem checkTerm_128 : natAllFrom 128 64 checkTerm = true := rfl
private theorem checkTerm_192 : natAllFrom 192 64 checkTerm = true := rfl

private theorem law1_is_terminal (s : Nat) (hs : s < 256) :
    Spec.returnsTotal (entryProgForBody Captured.program 0) [Spec.u8Val s]
      (Spec.retBool (Nat.beq s 8 || Nat.beq s 9 || Nat.beq s 10)) := by
  have hRun := isRetBool_sound
    (checkAll4 checkTerm checkTerm_0 checkTerm_64 checkTerm_128 checkTerm_192 hs)
  have hValid := valid_u8_1 Captured.body_0 rfl hs
  have hB := symRunSteps_entry_behavior (p := Captured.program) (defId := 0)
    (args := [.conc (Spec.u8Val s)]) rfl rfl (u8Env 0) hValid hRun
  exact ⟨hB.2.2.2.2, hB.2.2.2.1, hB.2.2.1⟩

/-! ## Body 1 (`can_transition_code`) -/

-- Law 5a & Law 2: `src >= 8` returns `false` for EVERY `dst < 256` without inspecting `dst`.
private noncomputable def checkSrcGe8 (src : Nat) : Bool :=
  if Nat.blt src 8 then true
  else isRetBool
    (symRunSteps Captured.body_1 20
      (symEntry Captured.body_1 [.conc (Spec.u8Val src), .scalar (.var 0 .i8 false)]))
    false

private theorem checkSrcGe8_0 : natAllFrom 0 64 checkSrcGe8 = true := rfl
private theorem checkSrcGe8_64 : natAllFrom 64 64 checkSrcGe8 = true := rfl
private theorem checkSrcGe8_128 : natAllFrom 128 64 checkSrcGe8 = true := rfl
private theorem checkSrcGe8_192 : natAllFrom 192 64 checkSrcGe8 = true := rfl

private theorem can_transition_src_ge8 {src dst : Nat}
    (hSrc : src < 256) (hDst : dst < 256) (hGe8 : 8 ≤ src) :
    Spec.returnsTotal (entryProgForBody Captured.program 1)
      [Spec.u8Val src, Spec.u8Val dst] (Spec.retBool false) := by
  have hChk := checkAll4 checkSrcGe8
    checkSrcGe8_0 checkSrcGe8_64 checkSrcGe8_128 checkSrcGe8_192 hSrc
  have hNotLt : Nat.blt src 8 = false := by
    cases hB : Nat.blt src 8 with
    | false => rfl
    | true =>
      have hLt := nat_lt_of_blt_eq_true hB
      exact absurd (Nat.lt_of_le_of_lt hGe8 hLt) (Nat.lt_irrefl _)
  dsimp only [checkSrcGe8] at hChk
  rw [hNotLt] at hChk
  have hRun := isRetBool_sound hChk
  have hArgsMap :
      ([.conc (Spec.u8Val src), .scalar (.var 0 .i8 false)] : List SymVal).map
          (SymVal.eval (u8Env dst)) =
        [Spec.u8Val src, Spec.u8Val dst] := by
    dsimp only [List.map, SymVal.eval, SymScalar.eval, u8Env, Spec.u8Val]
    rw [truncateBitsComp_u8_of_lt dst hDst]
  have hValid :
      ValidEntryArgs Captured.body_1
        (([.conc (Spec.u8Val src), .scalar (.var 0 .i8 false)] : List SymVal).map
          (SymVal.eval (u8Env dst))) := by
    rw [hArgsMap]
    exact valid_u8_2 Captured.body_1 rfl hSrc hDst
  have hB := symRunSteps_entry_behavior (p := Captured.program) (defId := 1)
    (args := [.conc (Spec.u8Val src), .scalar (.var 0 .i8 false)])
    rfl rfl (u8Env dst) hValid hRun
  rw [hArgsMap] at hB
  exact ⟨hB.2.2.2.2, hB.2.2.2.1, hB.2.2.1⟩

-- Law 5b: `src < 8` and `dst >= 11` returns `false` via state-forced `symRunSteps` (12-step fast exit).
private noncomputable def checkPairFalse (src dst : Nat) : Bool :=
  isRetBool
    (symRunSteps Captured.body_1 20
      (symEntry Captured.body_1 [.conc (Spec.u8Val src), .conc (Spec.u8Val dst)]))
    false

private noncomputable def checkDstGe11AllSrc (dst : Nat) : Bool :=
  if Nat.blt dst 11 then true
  else natAllFrom 0 8 (fun src => checkPairFalse src dst)

private theorem checkDstGe11_0  : natAllFrom   0 16 checkDstGe11AllSrc = true := rfl
private theorem checkDstGe11_1  : natAllFrom  16 16 checkDstGe11AllSrc = true := rfl
private theorem checkDstGe11_2  : natAllFrom  32 16 checkDstGe11AllSrc = true := rfl
private theorem checkDstGe11_3  : natAllFrom  48 16 checkDstGe11AllSrc = true := rfl
private theorem checkDstGe11_4  : natAllFrom  64 16 checkDstGe11AllSrc = true := rfl
private theorem checkDstGe11_5  : natAllFrom  80 16 checkDstGe11AllSrc = true := rfl
private theorem checkDstGe11_6  : natAllFrom  96 16 checkDstGe11AllSrc = true := rfl
private theorem checkDstGe11_7  : natAllFrom 112 16 checkDstGe11AllSrc = true := rfl
private theorem checkDstGe11_8  : natAllFrom 128 16 checkDstGe11AllSrc = true := rfl
private theorem checkDstGe11_9  : natAllFrom 144 16 checkDstGe11AllSrc = true := rfl
private theorem checkDstGe11_10 : natAllFrom 160 16 checkDstGe11AllSrc = true := rfl
private theorem checkDstGe11_11 : natAllFrom 176 16 checkDstGe11AllSrc = true := rfl
private theorem checkDstGe11_12 : natAllFrom 192 16 checkDstGe11AllSrc = true := rfl
private theorem checkDstGe11_13 : natAllFrom 208 16 checkDstGe11AllSrc = true := rfl
private theorem checkDstGe11_14 : natAllFrom 224 16 checkDstGe11AllSrc = true := rfl
private theorem checkDstGe11_15 : natAllFrom 240 16 checkDstGe11AllSrc = true := rfl

private theorem can_transition_dst_ge11 {src dst : Nat}
    (hSrcLt8 : src < 8) (hDst : dst < 256) (hGe11 : 11 ≤ dst) :
    Spec.returnsTotal (entryProgForBody Captured.program 1)
      [Spec.u8Val src, Spec.u8Val dst] (Spec.retBool false) := by
  have hDstChk := checkAll16 checkDstGe11AllSrc
    checkDstGe11_0  checkDstGe11_1  checkDstGe11_2  checkDstGe11_3
    checkDstGe11_4  checkDstGe11_5  checkDstGe11_6  checkDstGe11_7
    checkDstGe11_8  checkDstGe11_9  checkDstGe11_10 checkDstGe11_11
    checkDstGe11_12 checkDstGe11_13 checkDstGe11_14 checkDstGe11_15 hDst
  have hNotLt : Nat.blt dst 11 = false := by
    cases hB : Nat.blt dst 11 with
    | false => rfl
    | true =>
      have hLt := nat_lt_of_blt_eq_true hB
      exact absurd (Nat.lt_of_le_of_lt hGe11 hLt) (Nat.lt_irrefl _)
  dsimp only [checkDstGe11AllSrc] at hDstChk
  rw [hNotLt] at hDstChk
  change natAllFrom 0 8 (fun src => checkPairFalse src dst) = true at hDstChk
  have hRun := isRetBool_sound (natAllFrom_sound hDstChk (Nat.zero_le src) hSrcLt8)
  have hSrc256 : src < 256 := Nat.lt_trans hSrcLt8 (by decide)
  have hValid := valid_u8_2 Captured.body_1 rfl hSrc256 hDst
  have hB := symRunSteps_entry_behavior (p := Captured.program) (defId := 1)
    (args := [.conc (Spec.u8Val src), .conc (Spec.u8Val dst)]) rfl rfl (u8Env 0) hValid hRun
  exact ⟨hB.2.2.2.2, hB.2.2.2.1, hB.2.2.1⟩

-- Law 3: Irreflexivity `(s, s)` for `s < 8` (combined with `src >= 8` above covers all 256).
private noncomputable def checkSelfLoopLt8 (s : Nat) : Bool :=
  isRetBool
    (symRunSteps Captured.body_1 40
      (symEntry Captured.body_1 [.conc (Spec.u8Val s), .conc (Spec.u8Val s)]))
    false

private theorem checkSelfLoopLt8_all : natAllFrom 0 8 checkSelfLoopLt8 = true := rfl

private theorem law3_irreflexive (s : Nat) (hs : s < 256) :
    Spec.returnsTotal (entryProgForBody Captured.program 1)
      [Spec.u8Val s, Spec.u8Val s] (Spec.retBool false) := by
  cases Nat.lt_or_ge s 8 with
  | inr hGe8 => exact can_transition_src_ge8 hs hs hGe8
  | inl hLt8 =>
    have hRun := isRetBool_sound
      (natAllFrom_sound checkSelfLoopLt8_all (Nat.zero_le s) hLt8)
    have hValid := valid_u8_2 Captured.body_1 rfl hs hs
    have hB := symRunSteps_entry_behavior (p := Captured.program) (defId := 1)
      (args := [.conc (Spec.u8Val s), .conc (Spec.u8Val s)]) rfl rfl (u8Env 0) hValid hRun
    exact ⟨hB.2.2.2.2, hB.2.2.2.1, hB.2.2.1⟩

-- Law 4: Anti-bypass verification gate `(src, 8)` for `src < 8` (plus `src >= 8` covers all 256).
private noncomputable def checkDoneGateLt8 (src : Nat) : Bool :=
  isRetBool
    (symRunSteps Captured.body_1 40
      (symEntry Captured.body_1 [.conc (Spec.u8Val src), .conc (Spec.u8Val 8)]))
    (Nat.beq src 5)

private theorem checkDoneGateLt8_all : natAllFrom 0 8 checkDoneGateLt8 = true := rfl

private theorem law4_done_gate (src : Nat) (hSrc : src < 256) :
    Spec.returnsTotal (entryProgForBody Captured.program 1)
      [Spec.u8Val src, Spec.u8Val 8] (Spec.retBool (Nat.beq src 5)) := by
  cases Nat.lt_or_ge src 8 with
  | inr hGe8 =>
    have hNe5 : Nat.beq src 5 = false := by
      cases hEq : Nat.beq src 5 with
      | false => rfl
      | true =>
        have h5 := Nat.eq_of_beq_eq_true hEq
        rw [h5] at hGe8
        exact absurd hGe8 (by decide)
    rw [hNe5]
    exact can_transition_src_ge8 hSrc (dst := 8) (by decide) hGe8
  | inl hLt8 =>
    have hRun := isRetBool_sound
      (natAllFrom_sound checkDoneGateLt8_all (Nat.zero_le src) hLt8)
    have hValid := valid_u8_2 Captured.body_1 rfl hSrc (b := 8) (by decide)
    have hB := symRunSteps_entry_behavior (p := Captured.program) (defId := 1)
      (args := [.conc (Spec.u8Val src), .conc (Spec.u8Val 8)]) rfl rfl (u8Env 0) hValid hRun
    exact ⟨hB.2.2.2.2, hB.2.2.2.1, hB.2.2.1⟩

-- Law 5: Closed valid-state domain (`src >= 8 ∨ dst >= 11`).
private theorem law5_closed_domain (src dst : Nat)
    (hSrc : src < 256) (hDst : dst < 256) (hOut : 8 ≤ src ∨ 11 ≤ dst) :
    Spec.returnsTotal (entryProgForBody Captured.program 1)
      [Spec.u8Val src, Spec.u8Val dst] (Spec.retBool false) := by
  cases hOut with
  | inl hGe8 => exact can_transition_src_ge8 hSrc hDst hGe8
  | inr hGe11 =>
    cases Nat.lt_or_ge src 8 with
    | inr hGe8 => exact can_transition_src_ge8 hSrc hDst hGe8
    | inl hLt8 => exact can_transition_dst_ge11 hLt8 hDst hGe11

-- Law 2: Terminal immutability (`src ∈ {8, 9, 10}` is a direct corollary of `8 ≤ src`).
private theorem law2_terminal_immutable (src dst : Nat)
    (hSrc : src < 256) (hDst : dst < 256) (hTerm : src = 8 ∨ src = 9 ∨ src = 10) :
    Spec.returnsTotal (entryProgForBody Captured.program 1)
      [Spec.u8Val src, Spec.u8Val dst] (Spec.retBool false) := by
  have hGe8 : 8 ≤ src := by
    cases hTerm with
    | inl h8 => rw [h8]; decide
    | inr h910 =>
      cases h910 with
      | inl h9 => rw [h9]; decide
      | inr h10 => rw [h10]; decide
  exact can_transition_src_ge8 hSrc hDst hGe8

-- Law 6: Human override escape hatch (`src < 8` -> `cancelled = 9` and `human_closed = 10`).
private noncomputable def checkCancelLt8 (src : Nat) : Bool :=
  isRetBool
    (symRunSteps Captured.body_1 40
      (symEntry Captured.body_1 [.conc (Spec.u8Val src), .conc (Spec.u8Val 9)]))
    true

private noncomputable def checkHumanCloseLt8 (src : Nat) : Bool :=
  isRetBool
    (symRunSteps Captured.body_1 40
      (symEntry Captured.body_1 [.conc (Spec.u8Val src), .conc (Spec.u8Val 10)]))
    true

private theorem checkCancelLt8_all : natAllFrom 0 8 checkCancelLt8 = true := rfl
private theorem checkHumanCloseLt8_all : natAllFrom 0 8 checkHumanCloseLt8 = true := rfl

private theorem law6_human_override (src : Nat) (hLt8 : src < 8) :
    Spec.returnsTotal (entryProgForBody Captured.program 1)
      [Spec.u8Val src, Spec.u8Val 9] (Spec.retBool true) ∧
    Spec.returnsTotal (entryProgForBody Captured.program 1)
      [Spec.u8Val src, Spec.u8Val 10] (Spec.retBool true) := by
  have hSrc256 : src < 256 := Nat.lt_trans hLt8 (by decide)
  have hRun9 := isRetBool_sound
    (natAllFrom_sound checkCancelLt8_all (Nat.zero_le src) hLt8)
  have hValid9 := valid_u8_2 Captured.body_1 rfl hSrc256 (b := 9) (by decide)
  have hB9 := symRunSteps_entry_behavior (p := Captured.program) (defId := 1)
    (args := [.conc (Spec.u8Val src), .conc (Spec.u8Val 9)])
    rfl rfl (u8Env 0) hValid9 hRun9
  have hRun10 := isRetBool_sound
    (natAllFrom_sound checkHumanCloseLt8_all (Nat.zero_le src) hLt8)
  have hValid10 := valid_u8_2 Captured.body_1 rfl hSrc256 (b := 10) (by decide)
  have hB10 := symRunSteps_entry_behavior (p := Captured.program) (defId := 1)
    (args := [.conc (Spec.u8Val src), .conc (Spec.u8Val 10)])
    rfl rfl (u8Env 0) hValid10 hRun10
  exact ⟨⟨hB9.2.2.2.2, hB9.2.2.2.1, hB9.2.2.1⟩,
         ⟨hB10.2.2.2.2, hB10.2.2.2.1, hB10.2.2.1⟩⟩

/-! ## Body 2 (`lease_ttl_ms`) -/

private noncomputable def expectedLeaseTtl (s : Nat) (isExplore : Bool) : Nat :=
  if Nat.beq s 1 then 600000
  else if Nat.beq s 2 then 600000
  else if Nat.beq s 3 then (if isExplore then 600000 else 3600000)
  else if Nat.beq s 4 then 1800000
  else 0

private noncomputable def checkLease (isExplore : Bool) (s : Nat) : Bool :=
  isRetI64
    (symRunSteps Captured.body_2 16
      (symEntry Captured.body_2 [.conc (Spec.u8Val s), .conc (.bool isExplore)]))
    (expectedLeaseTtl s isExplore)

private theorem checkLeaseF_0 : natAllFrom 0 64 (checkLease false) = true := rfl
private theorem checkLeaseF_64 : natAllFrom 64 64 (checkLease false) = true := rfl
private theorem checkLeaseF_128 : natAllFrom 128 64 (checkLease false) = true := rfl
private theorem checkLeaseF_192 : natAllFrom 192 64 (checkLease false) = true := rfl

private theorem checkLeaseT_0 : natAllFrom 0 64 (checkLease true) = true := rfl
private theorem checkLeaseT_64 : natAllFrom 64 64 (checkLease true) = true := rfl
private theorem checkLeaseT_128 : natAllFrom 128 64 (checkLease true) = true := rfl
private theorem checkLeaseT_192 : natAllFrom 192 64 (checkLease true) = true := rfl

private theorem lease_exact (s : Nat) (isExplore : Bool) (hs : s < 256) :
    Spec.returnsTotal (entryProgForBody Captured.program 2)
      [Spec.u8Val s, .bool isExplore]
      (Spec.retI64 (expectedLeaseTtl s isExplore)) := by
  have hChk : checkLease isExplore s = true := by
    cases isExplore with
    | false =>
      exact checkAll4 (checkLease false)
        checkLeaseF_0 checkLeaseF_64 checkLeaseF_128 checkLeaseF_192 hs
    | true =>
      exact checkAll4 (checkLease true)
        checkLeaseT_0 checkLeaseT_64 checkLeaseT_128 checkLeaseT_192 hs
  have hRun := isRetI64_sound hChk
  have hValid := valid_u8_bool Captured.body_2 rfl hs isExplore
  have hB := symRunSteps_entry_behavior (p := Captured.program) (defId := 2)
    (args := [.conc (Spec.u8Val s), .conc (.bool isExplore)]) rfl rfl (u8Env 0) hValid hRun
  exact ⟨hB.2.2.2.2, hB.2.2.2.1, hB.2.2.1⟩

private theorem law7_lease_ttl (s : Nat) (isExplore : Bool) (hs : s < 256) :
    ((1 ≤ s ∧ s ≤ 4) →
      Spec.returnsTotalPred (entryProgForBody Captured.program 2)
        [Spec.u8Val s, .bool isExplore]
        (fun out => ∃ ttl : Nat, out = Spec.retI64 ttl ∧ 600000 ≤ ttl ∧ ttl ≤ 3600000)) ∧
    (s = 3 →
      Spec.returnsTotal (entryProgForBody Captured.program 2)
        [Spec.u8Val 3, .bool isExplore]
        (Spec.retI64 (if isExplore then 600000 else 3600000))) ∧
    ((s = 0 ∨ 5 ≤ s) →
      Spec.returnsTotal (entryProgForBody Captured.program 2)
        [Spec.u8Val s, .bool isExplore]
        (Spec.retI64 0)) := by
  have hExact := lease_exact s isExplore hs
  refine ⟨?_, ?_, ?_⟩
  · intro ⟨hLo, hHi⟩
    refine returnsTotalPred_of_returnsTotal hExact
      ⟨expectedLeaseTtl s isExplore, rfl, ?_⟩
    cases isExplore <;> cases s with
    | zero => cases hLo
    | succ s1 =>
      cases s1 with
      | zero => exact ⟨by decide, by decide⟩
      | succ s2 =>
        cases s2 with
        | zero => exact ⟨by decide, by decide⟩
        | succ s3 =>
          cases s3 with
          | zero => exact ⟨by decide, by decide⟩
          | succ s4 =>
            cases s4 with
            | zero => exact ⟨by decide, by decide⟩
            | succ s5 =>
              have h0 := Nat.le_of_succ_le_succ (Nat.le_of_succ_le_succ
                (Nat.le_of_succ_le_succ (Nat.le_of_succ_le_succ hHi)))
              cases h0
  · intro h3
    subst h3
    exact hExact
  · intro hZero
    have hTtl0 : expectedLeaseTtl s isExplore = 0 := by
      cases hZero with
      | inl h0 => subst h0; rfl
      | inr hGe5 =>
        cases s with
        | zero => rfl
        | succ s1 =>
          cases s1 with
          | zero => exact absurd hGe5 (by decide)
          | succ s2 =>
            cases s2 with
            | zero => exact absurd hGe5 (by decide)
            | succ s3 =>
              cases s3 with
              | zero => exact absurd hGe5 (by decide)
              | succ s4 =>
                cases s4 with
                | zero => exact absurd hGe5 (by decide)
                | succ _ => rfl
    rw [hTtl0] at hExact
    exact hExact

/-! ## Top-Level `CrateTheorem` Verification -/

private theorem u8_of_checkVal {v : Val} (h : checkVal v (.int .i8 false) = true) :
    ∃ n : Nat, n < 256 ∧ v = Spec.u8Val n := by
  let ⟨bits, hv, hTrunc⟩ := checkVal_int_iff.mp h
  refine ⟨bits.toNat, ?_, ?_⟩
  · have hEq : (truncateBits .i8 bits).toNat = bits.toNat := congrArg BitVec.toNat hTrunc
    rw [toNat_truncateBits] at hEq
    rw [← hEq]
    exact Nat.mod_lt _ (by decide)
  · rw [hv]
    dsimp only [Spec.u8Val]
    rw [bv_ofNat_toNat]

private noncomputable def isRetAnyBool : SymRes → Bool
  | .ret (.conc (.bool _)) => true
  | _ => false

private theorem isRetAnyBool_sound {r : SymRes} (h : isRetAnyBool r = true) :
    ∃ b : Bool, r = .ret (.conc (.bool b)) := by
  cases r with
  | step _ => cases h
  | stuck => cases h
  | ret v =>
    cases v with
    | conc c =>
      cases c with
      | bool b => exact ⟨b, rfl⟩
      | _ => cases h
    | _ => cases h

private noncomputable def checkCoreRow (src : Nat) : Bool :=
  natAllFrom 0 11 (fun dst =>
    isRetAnyBool (symRunSteps Captured.body_1 40
      (symEntry Captured.body_1 [.conc (Spec.u8Val src), .conc (Spec.u8Val dst)])))

private theorem checkCore_0 : checkCoreRow 0 = true := rfl
private theorem checkCore_1 : checkCoreRow 1 = true := rfl
private theorem checkCore_2 : checkCoreRow 2 = true := rfl
private theorem checkCore_3 : checkCoreRow 3 = true := rfl
private theorem checkCore_4 : checkCoreRow 4 = true := rfl
private theorem checkCore_5 : checkCoreRow 5 = true := rfl
private theorem checkCore_6 : checkCoreRow 6 = true := rfl
private theorem checkCore_7 : checkCoreRow 7 = true := rfl

private theorem checkCoreRow_all {src : Nat} (hLt8 : src < 8) :
    checkCoreRow src = true := by
  cases src with
  | zero => exact checkCore_0
  | succ s1 =>
    cases s1 with
    | zero => exact checkCore_1
    | succ s2 =>
      cases s2 with
      | zero => exact checkCore_2
      | succ s3 =>
        cases s3 with
        | zero => exact checkCore_3
        | succ s4 =>
          cases s4 with
          | zero => exact checkCore_4
          | succ s5 =>
            cases s5 with
            | zero => exact checkCore_5
            | succ s6 =>
              cases s6 with
              | zero => exact checkCore_6
              | succ s7 =>
                cases s7 with
                | zero => exact checkCore_7
                | succ s8 =>
                  have h0 := Nat.le_of_succ_le_succ (Nat.le_of_succ_le_succ
                    (Nat.le_of_succ_le_succ (Nat.le_of_succ_le_succ
                      (Nat.le_of_succ_le_succ (Nat.le_of_succ_le_succ
                        (Nat.le_of_succ_le_succ (Nat.le_of_succ_le_succ hLt8)))))))
                  cases h0

private theorem body1_verified :
    BodyVerified Captured.program 1 Captured.body_1
      (Spec.specs.safety Captured.body_1.identity) := by
  refine ⟨rfl, rfl, ?_⟩
  intro args hValid _
  have hMatch :
      checkArgsMatch args [.int .i8 false, .int .i8 false] = true := hValid
  let ⟨v1, rest1, hArgs1, hV1, hMatch1⟩ := checkArgsMatch_cons_iff.mp hMatch
  let ⟨v2, rest2, hArgs2, hV2, hMatch2⟩ := checkArgsMatch_cons_iff.mp hMatch1
  cases rest2 with
  | cons _ _ => cases hMatch2
  | nil =>
    subst hArgs2
    subst hArgs1
    let ⟨src, hSrc, hv1⟩ := u8_of_checkVal hV1
    let ⟨dst, hDst, hv2⟩ := u8_of_checkVal hV2
    subst hv1
    subst hv2
    cases Nat.lt_or_ge src 8 with
    | inr hGe8 => exact (can_transition_src_ge8 hSrc hDst hGe8).1.1
    | inl hLt8 =>
      cases Nat.lt_or_ge dst 11 with
      | inr hGe11 => exact (can_transition_dst_ge11 hLt8 hDst hGe11).1.1
      | inl hLt11 =>
        have hRow := checkCoreRow_all hLt8
        have hCell := natAllFrom_sound hRow (Nat.zero_le dst) hLt11
        let ⟨b, hRun⟩ := isRetAnyBool_sound hCell
        have hB := symRunSteps_entry_behavior (p := Captured.program) (defId := 1)
          (args := [.conc (Spec.u8Val src), .conc (Spec.u8Val dst)])
          rfl rfl (u8Env 0) hValid hRun
        exact hB.2.2.2.2.1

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
        exact body1_verified
      | succ id2 =>
        cases id2 with
        | zero =>
          have hEq : Captured.body_2 = body := Option.some.inj found
          subst body
          exact bodyVerified_of_autoVerifyAcyclic found rfl rfl
        | succ _ => cases found
  · refine ⟨⟨Captured.body_0, rfl, by decide⟩,
            ⟨Captured.body_1, rfl, by decide⟩,
            ⟨Captured.body_2, rfl, by decide⟩,
            law1_is_terminal,
            law2_terminal_immutable,
            law3_irreflexive,
            law4_done_gate,
            law5_closed_domain,
            law6_human_override,
            law7_lease_ttl⟩

end Proof
