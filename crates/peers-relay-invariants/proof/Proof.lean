module
prelude
public import Expected
import Init.Data.Nat.Basic
import Init.Data.BitVec.BasicAux
import Anneal.InitLemmas
import Anneal.MirWp
import Anneal.AiPcc
import Anneal.MirSymExec
import Anneal.PureLift.BvLin

namespace Proof

open Trusted.MirAst Trusted.MirSemantics Anneal.MirWp Anneal.MirSymExec
open Anneal.MirTotal Anneal.PureLift.BvLin
open Anneal.AiPcc.AutoProve

/-! ## Generic Scalar, Environment, and Symbolic-Path Helpers -/

private theorem pow64_lt_pow128 : Spec.U64_MOD < Nat.pow 2 128 := by decide
private theorem u8_lt_pow128 : 256 < Nat.pow 2 128 := by decide
private theorem u64_max_succ_eq_mod : Spec.U64_MAX + 1 = Spec.U64_MOD := by decide
private theorem bool_false_or (b : Bool) : (false || b) = b := rfl

private theorem nat_le_of_not_lt {a b : Nat} (h : ¬ (a < b)) : b ≤ a := by
  cases Nat.lt_or_ge a b with
  | inl hlt => exact False.elim (h hlt)
  | inr hge => exact hge

private theorem nat_lt_of_not_le {a b : Nat} (h : ¬ (a ≤ b)) : b < a := by
  cases Nat.lt_or_ge b a with
  | inl hlt => exact hlt
  | inr hge => exact False.elim (h hge)

private theorem nat_lt_256_toNat (n : Nat) (hn : n < 256) :
    (BitVec.ofNat 128 n).toNat < intWidthModulus .i8 := by
  rw [bv_toNat_ofNat]
  exact Nat.lt_of_le_of_lt (Nat.mod_le _ _) hn

private theorem nat_lt_u64_toNat (n : Nat) (hn : n < Spec.U64_MOD) :
    (BitVec.ofNat 128 n).toNat < intWidthModulus .i64 := by
  rw [bv_toNat_ofNat]
  exact Nat.lt_of_le_of_lt (Nat.mod_le _ _) hn

private theorem u8_ofNat_toNat (n : Nat) (hn : n < 256) :
    (BitVec.ofNat 128 n).toNat = n := by
  rw [bv_toNat_ofNat]
  exact Anneal.InitLemmas.nat_mod_eq_of_lt (Nat.lt_trans hn u8_lt_pow128)

private theorem u64_ofNat_toNat (n : Nat) (hn : n < Spec.U64_MOD) :
    (BitVec.ofNat 128 n).toNat = n := by
  rw [bv_toNat_ofNat]
  exact Anneal.InitLemmas.nat_mod_eq_of_lt (Nat.lt_trans hn pow64_lt_pow128)

private theorem truncateBitsComp_u8_of_lt (n : Nat) (hn : n < 256) :
    truncateBitsComp .i8 (BitVec.ofNat 128 n) = BitVec.ofNat 128 n := by
  rw [truncateBitsComp_eq]
  exact truncateBits_of_toNat_lt (nat_lt_256_toNat n hn)

private theorem truncateBitsComp_u64_of_lt (n : Nat) (hn : n < Spec.U64_MOD) :
    truncateBitsComp .i64 (BitVec.ofNat 128 n) = BitVec.ofNat 128 n := by
  rw [truncateBitsComp_eq]
  exact truncateBits_of_toNat_lt (nat_lt_u64_toNat n hn)

private noncomputable def env1 (v0 : Val) : SymEnv := fun _ => v0

private noncomputable def env2 (v0 v1 : Val) : SymEnv :=
  fun i => cond (Nat.beq i 0) v0 v1

private theorem valid_u8_1 (body : Body)
    (hSig : (body.locals.drop 1).take body.argumentCount = [.int .i8 false])
    {n : Nat} (hn : n < 256) :
    ValidEntryArgs body [Spec.u8Val n] := by
  unfold ValidEntryArgs
  rw [hSig]
  exact checkArgsMatch_cons_iff.mpr
    ⟨Spec.u8Val n, [], rfl, checkVal_scalar_of_toNat_lt (nat_lt_256_toNat n hn), rfl⟩

private theorem valid_u64_1 (body : Body)
    (hSig : (body.locals.drop 1).take body.argumentCount = [.int .i64 false])
    {n : Nat} (hn : n < Spec.U64_MOD) :
    ValidEntryArgs body [Spec.u64Val n] := by
  unfold ValidEntryArgs
  rw [hSig]
  exact checkArgsMatch_cons_iff.mpr
    ⟨Spec.u64Val n, [], rfl, checkVal_scalar_of_toNat_lt (nat_lt_u64_toNat n hn), rfl⟩

private theorem valid_u8_u64 (body : Body)
    (hSig : (body.locals.drop 1).take body.argumentCount = [.int .i8 false, .int .i64 false])
    {a b : Nat} (ha : a < 256) (hb : b < Spec.U64_MOD) :
    ValidEntryArgs body [Spec.u8Val a, Spec.u64Val b] := by
  unfold ValidEntryArgs
  rw [hSig]
  refine checkArgsMatch_cons_iff.mpr
    ⟨Spec.u8Val a, [Spec.u64Val b], rfl,
      checkVal_scalar_of_toNat_lt (nat_lt_256_toNat a ha), ?_⟩
  exact checkArgsMatch_cons_iff.mpr
    ⟨Spec.u64Val b, [], rfl, checkVal_scalar_of_toNat_lt (nat_lt_u64_toNat b hb), rfl⟩

private theorem valid_u64_u64 (body : Body)
    (hSig : (body.locals.drop 1).take body.argumentCount = [.int .i64 false, .int .i64 false])
    {a b : Nat} (ha : a < Spec.U64_MOD) (hb : b < Spec.U64_MOD) :
    ValidEntryArgs body [Spec.u64Val a, Spec.u64Val b] := by
  unfold ValidEntryArgs
  rw [hSig]
  refine checkArgsMatch_cons_iff.mpr
    ⟨Spec.u64Val a, [Spec.u64Val b], rfl,
      checkVal_scalar_of_toNat_lt (nat_lt_u64_toNat a ha), ?_⟩
  exact checkArgsMatch_cons_iff.mpr
    ⟨Spec.u64Val b, [], rfl, checkVal_scalar_of_toNat_lt (nat_lt_u64_toNat b hb), rfl⟩

private theorem valid_u8_u8_u64 (body : Body)
    (hSig : (body.locals.drop 1).take body.argumentCount =
      [.int .i8 false, .int .i8 false, .int .i64 false])
    {a b c : Nat} (ha : a < 256) (hb : b < 256) (hc : c < Spec.U64_MOD) :
    ValidEntryArgs body [Spec.u8Val a, Spec.u8Val b, Spec.u64Val c] := by
  unfold ValidEntryArgs
  rw [hSig]
  refine checkArgsMatch_cons_iff.mpr
    ⟨Spec.u8Val a, [Spec.u8Val b, Spec.u64Val c], rfl,
      checkVal_scalar_of_toNat_lt (nat_lt_256_toNat a ha), ?_⟩
  refine checkArgsMatch_cons_iff.mpr
    ⟨Spec.u8Val b, [Spec.u64Val c], rfl,
      checkVal_scalar_of_toNat_lt (nat_lt_256_toNat b hb), ?_⟩
  exact checkArgsMatch_cons_iff.mpr
    ⟨Spec.u64Val c, [], rfl, checkVal_scalar_of_toNat_lt (nat_lt_u64_toNat c hc), rfl⟩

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

private theorem u64_of_checkVal {v : Val} (h : checkVal v (.int .i64 false) = true) :
    ∃ n : Nat, n < Spec.U64_MOD ∧ v = Spec.u64Val n := by
  let ⟨bits, hv, hTrunc⟩ := checkVal_int_iff.mp h
  refine ⟨bits.toNat, ?_, ?_⟩
  · have hEq : (truncateBits .i64 bits).toNat = bits.toNat := congrArg BitVec.toNat hTrunc
    rw [toNat_truncateBits] at hEq
    rw [← hEq]
    exact Nat.mod_lt _ (by decide)
  · rw [hv]
    dsimp only [Spec.u64Val]
    rw [bv_ofNat_toNat]

private theorem returnsTotal_of_executes {p : Program} {defId : DefId} {body : Body}
    {args : List Val} {ret : Val}
    (hBody : Trusted.MirSemantics.getElem? p.bodies defId = some body)
    (hAdm : BodyStaticAdmitted p body = true)
    (hArgs : ValidEntryArgs body args)
    (hExec : Executes body (mkState 0 0 (initLocalsLoop body args 0 body.locals)) ret)
    (h_nocall : bodyHasAnyCall body = false := by rfl) :
    Spec.returnsTotal (entryProgForBody p defId) args (.returned ⟨ret, ⟨[]⟩⟩) := by
  let ⟨fuel, hRuns⟩ := executes_iff_wpState.mp hExec
  have hExecProg :
      execProg (entryProgForBody p defId) fuel { args := args }
        (fun outcome => outcome = .returned ⟨ret, ⟨[]⟩⟩) := by
    unfold execProg
    rw [initState_entryProgForBody hBody hAdm hArgs]
    exact execOutcomeState_entryProg_of_noFault hBody
      (isSingleFrame0_mkState 0 0 _) hRuns h_nocall
  have hAll := spec_and_behavior_of_wp_eq (wpProg_of_execProg hExecProg)
  exact ⟨hAll.2.2.2 _ rfl, hAll.2.2.1, hAll.2.1⟩

private theorem returnsTotalPred_of_returnsTotal {entry : Program}
    {args : List Val} {out : TerminalOut} {P : TerminalOut → Prop}
    (hRet : Spec.returnsTotal entry args out) (hP : P out) :
    Spec.returnsTotalPred entry args P := by
  refine ⟨⟨hRet.1.1, fun o hBeh => ?_⟩, hRet.2.1, out, hRet.2.2, hP⟩
  have hEq : o = out := hRet.1.2 o hBeh
  rw [hEq]
  exact hP

private theorem listAll_sound {α : Type} {xs : List α} {f : α → Bool} {x : α}
    (hAll : xs.all f = true) (hMem : x ∈ xs) : f x = true := by
  induction xs with
  | nil => cases hMem
  | cons hd tl ih =>
    dsimp only [List.all] at hAll
    cases hMem with
    | head _ => exact Anneal.InitLemmas.bool_and_left hAll
    | tail _ hT => exact ih (Anneal.InitLemmas.bool_and_right hAll) hT

private noncomputable def checkPaths (body : Body) (fuel : Nat)
    (argsTemplate : List SymVal) (pred : SymBool × SymVal → Bool) : Bool :=
  match symRunPaths body fuel (.lit true) (symEntry body argsTemplate) with
  | some paths => paths.all pred
  | none => false

private theorem runPaths_check_sound {body : Body} {fuel : Nat}
    {argsTemplate : List SymVal} {pred : SymBool × SymVal → Bool}
    (hChk : checkPaths body fuel argsTemplate pred = true)
    (env : SymEnv) :
    ∃ lf : SymBool × SymVal,
      pred lf = true ∧
      lf.1.eval env = true ∧
      Executes body (mkState 0 0 (initLocalsLoop body
        (argsTemplate.map (SymVal.eval env)) 0 body.locals)) (lf.2.eval env) := by
  unfold checkPaths at hChk
  cases hRun : symRunPaths body fuel (.lit true) (symEntry body argsTemplate) with
  | none => rw [hRun] at hChk; cases hChk
  | some paths =>
    rw [hRun] at hChk
    let ⟨lf, hMem, hEv, hExec⟩ := symRunPaths_sound rfl hRun env rfl
    rw [symEntry_toState] at hExec
    exact ⟨lf, listAll_sound hChk hMem, hEv, hExec⟩

private noncomputable def hasAtom (pc : SymBool) (p : SymBool → Bool) : Bool :=
  if p pc then true
  else match pc with
    | .bin .bitAnd l r => hasAtom l p || hasAtom r p
    | _ => false

private theorem hasAtom_sound {pc : SymBool} {p : SymBool → Bool} {env : SymEnv}
    (hHas : hasAtom pc p = true) (hEv : pc.eval env = true) :
    ∃ a : SymBool, p a = true ∧ a.eval env = true := by
  induction pc with
  | lit b =>
    unfold hasAtom at hHas
    cases hp : p (.lit b) with
    | true => exact ⟨.lit b, hp, hEv⟩
    | false => rw [hp] at hHas; cases hHas
  | var id =>
    unfold hasAtom at hHas
    cases hp : p (.var id) with
    | true => exact ⟨.var id, hp, hEv⟩
    | false => rw [hp] at hHas; cases hHas
  | not a _ =>
    unfold hasAtom at hHas
    cases hp : p (.not a) with
    | true => exact ⟨.not a, hp, hEv⟩
    | false => rw [hp] at hHas; cases hHas
  | cmp op l r =>
    unfold hasAtom at hHas
    cases hp : p (.cmp op l r) with
    | true => exact ⟨.cmp op l r, hp, hEv⟩
    | false => rw [hp] at hHas; cases hHas
  | bin op l r ihl ihr =>
    unfold hasAtom at hHas
    cases hp : p (.bin op l r) with
    | true => exact ⟨.bin op l r, hp, hEv⟩
    | false =>
      rw [hp] at hHas
      cases op with
      | bitAnd =>
        change (hasAtom l p || hasAtom r p) = true at hHas
        dsimp only [SymBool.eval] at hEv
        rw [evalBinOpComp_eq] at hEv
        change (l.eval env && r.eval env) = true at hEv
        have hL := Anneal.InitLemmas.bool_and_left hEv
        have hR := Anneal.InitLemmas.bool_and_right hEv
        cases hl : hasAtom l p with
        | true => exact ihl hl hL
        | false =>
          rw [hl, bool_false_or] at hHas
          exact ihr hHas hR
      | _ => cases hHas

/-! ## Symbolic Comparison, Arithmetic, and Return Value Evaluators -/

private theorem int_ofNat_beq_true_iff (a b : Nat) :
    (Int.ofNat a == Int.ofNat b) = true ↔ a = b := by
  constructor
  · intro h
    exact Int.ofNat.inj (int_beq_iff_eq.mp h)
  · intro h
    subst h
    exact int_beq_self_eq_true (Int.ofNat a)

private theorem int_ofNat_beq_false_iff (a b : Nat) :
    (Int.ofNat a == Int.ofNat b) = false ↔ a ≠ b := by
  constructor
  · intro h hEq
    have hT := (int_ofNat_beq_true_iff a b).mpr hEq
    rw [hT] at h; cases h
  · intro hNe
    cases hb : (Int.ofNat a == Int.ofNat b) with
    | false => rfl
    | true => exact False.elim (hNe ((int_ofNat_beq_true_iff a b).mp hb))

private theorem mod_add_sub_cancel {a b M : Nat} (hba : b ≤ a) (haM : a < M) :
    Nat.mod (a + (M - b)) M = a - b := by
  have hbM : b ≤ M := Nat.le_of_lt (Nat.lt_of_le_of_lt hba haM)
  have h1 : a + (M - b) = ((a - b) + b) + (M - b) := by
    rw [Anneal.InitLemmas.nat_sub_add_cancel hba]
  have h2 : ((a - b) + b) + (M - b) = (a - b) + (b + (M - b)) := Nat.add_assoc _ _ _
  have h3 : b + (M - b) = M := by
    rw [Nat.add_comm b (M - b), Anneal.InitLemmas.nat_sub_add_cancel hbM]
  rw [h1, h2, h3, Anneal.InitLemmas.nat_add_mod_self_right]
  exact Anneal.InitLemmas.nat_mod_eq_of_lt (Nat.lt_of_le_of_lt (Nat.sub_le a b) haM)

private theorem eval_var_u64 {env : SymEnv} {idx n : Nat}
    (hn : n < Spec.U64_MOD) (hEnv : env idx = Spec.u64Val n) :
    (SymScalar.var idx .i64 false).eval env = ⟨.i64, false, BitVec.ofNat 128 n⟩ := by
  dsimp only [SymScalar.eval]
  rw [hEnv]
  dsimp only [Spec.u64Val]
  rw [truncateBitsComp_u64_of_lt n hn]

private theorem eval_var_u8 {env : SymEnv} {idx n : Nat}
    (hn : n < 256) (hEnv : env idx = Spec.u8Val n) :
    (SymScalar.var idx .i8 false).eval env = ⟨.i8, false, BitVec.ofNat 128 n⟩ := by
  dsimp only [SymScalar.eval]
  rw [hEnv]
  dsimp only [Spec.u8Val]
  rw [truncateBitsComp_u8_of_lt n hn]

private theorem eval_lit_u64 (env : SymEnv) (bits : BitVec 128) (k : Nat)
    (hk : k < Spec.U64_MOD) (hBits : bits.toNat = k) :
    (SymScalar.lit ⟨.i64, false, bits⟩).eval env = ⟨.i64, false, BitVec.ofNat 128 k⟩ := by
  have hBv : bits = BitVec.ofNat 128 k := by
    rw [← hBits]; exact (bv_ofNat_toNat bits).symm
  dsimp only [SymScalar.eval]
  rw [hBv, truncateBitsComp_u64_of_lt k hk]

private theorem eval_lit_u8 (env : SymEnv) (bits : BitVec 128) (k : Nat)
    (hk : k < 256) (hBits : bits.toNat = k) :
    (SymScalar.lit ⟨.i8, false, bits⟩).eval env = ⟨.i8, false, BitVec.ofNat 128 k⟩ := by
  have hBv : bits = BitVec.ofNat 128 k := by
    rw [← hBits]; exact (bv_ofNat_toNat bits).symm
  dsimp only [SymScalar.eval]
  rw [hBv, truncateBitsComp_u8_of_lt k hk]

private theorem eval_cmp_u64_lt {env : SymEnv} {idx n k : Nat} {bits : BitVec 128}
    (hn : n < Spec.U64_MOD) (hk : k < Spec.U64_MOD)
    (hEnv : env idx = Spec.u64Val n) (hBits : bits.toNat = k) :
    (SymBool.cmp .lt (.var idx .i64 false) (.lit ⟨.i64, false, bits⟩)).eval env =
      decide (n < k) := by
  dsimp only [SymBool.eval]
  rw [eval_var_u64 hn hEnv, eval_lit_u64 env bits k hk hBits, evalBinOpComp_eq]
  rw [(evalBinOp_cmp_eq .i64 false (BitVec.ofNat 128 n) (BitVec.ofNat 128 k)).2.2.1]
  dsimp only
  rw [decodeScalar_unsigned_of_lt (nat_lt_u64_toNat n hn),
      decodeScalar_unsigned_of_lt (nat_lt_u64_toNat k hk),
      u64_ofNat_toNat n hn, u64_ofNat_toNat k hk]
  cases Nat.lt_or_ge n k with
  | inl h =>
    rw [decide_eq_true h, decide_eq_true ((Anneal.InitLemmas.int_ofNat_lt_iff n k).mpr h)]
  | inr h =>
    have hNot : ¬ (n < k) := Nat.not_lt_of_ge h
    rw [decide_eq_false hNot,
        decide_eq_false (fun hi => hNot ((Anneal.InitLemmas.int_ofNat_lt_iff n k).mp hi))]

private theorem eval_cmp_u64_le {env : SymEnv} {idx n k : Nat} {bits : BitVec 128}
    (hn : n < Spec.U64_MOD) (hk : k < Spec.U64_MOD)
    (hEnv : env idx = Spec.u64Val n) (hBits : bits.toNat = k) :
    (SymBool.cmp .le (.var idx .i64 false) (.lit ⟨.i64, false, bits⟩)).eval env =
      decide (n ≤ k) := by
  dsimp only [SymBool.eval]
  rw [eval_var_u64 hn hEnv, eval_lit_u64 env bits k hk hBits, evalBinOpComp_eq]
  rw [(evalBinOp_cmp_eq .i64 false (BitVec.ofNat 128 n) (BitVec.ofNat 128 k)).2.2.2.1]
  dsimp only
  rw [decodeScalar_unsigned_of_lt (nat_lt_u64_toNat n hn),
      decodeScalar_unsigned_of_lt (nat_lt_u64_toNat k hk),
      u64_ofNat_toNat n hn, u64_ofNat_toNat k hk]
  cases Nat.lt_or_ge k n with
  | inr h =>
    rw [decide_eq_true h, decide_eq_true ((Anneal.InitLemmas.int_ofNat_le_iff n k).mpr h)]
  | inl h =>
    have hNot : ¬ (n ≤ k) := Nat.not_le_of_gt h
    rw [decide_eq_false hNot,
        decide_eq_false (fun hi => hNot ((Anneal.InitLemmas.int_ofNat_le_iff n k).mp hi))]

private theorem eval_cmp_u64_ge {env : SymEnv} {idx n k : Nat} {bits : BitVec 128}
    (hn : n < Spec.U64_MOD) (hk : k < Spec.U64_MOD)
    (hEnv : env idx = Spec.u64Val n) (hBits : bits.toNat = k) :
    (SymBool.cmp .ge (.var idx .i64 false) (.lit ⟨.i64, false, bits⟩)).eval env =
      decide (k ≤ n) := by
  dsimp only [SymBool.eval]
  rw [eval_var_u64 hn hEnv, eval_lit_u64 env bits k hk hBits, evalBinOpComp_eq]
  rw [(evalBinOp_cmp_eq .i64 false (BitVec.ofNat 128 n) (BitVec.ofNat 128 k)).2.2.2.2.2]
  dsimp only
  rw [decodeScalar_unsigned_of_lt (nat_lt_u64_toNat n hn),
      decodeScalar_unsigned_of_lt (nat_lt_u64_toNat k hk),
      u64_ofNat_toNat n hn, u64_ofNat_toNat k hk]
  cases Nat.lt_or_ge n k with
  | inr h =>
    rw [decide_eq_true h, decide_eq_true ((Anneal.InitLemmas.int_ofNat_le_iff k n).mpr h)]
  | inl h =>
    have hNot : ¬ (k ≤ n) := Nat.not_le_of_gt h
    rw [decide_eq_false hNot,
        decide_eq_false (fun hi => hNot ((Anneal.InitLemmas.int_ofNat_le_iff k n).mp hi))]

private theorem eval_cmp_u64_gt {env : SymEnv} {idx n k : Nat} {bits : BitVec 128}
    (hn : n < Spec.U64_MOD) (hk : k < Spec.U64_MOD)
    (hEnv : env idx = Spec.u64Val n) (hBits : bits.toNat = k) :
    (SymBool.cmp .gt (.var idx .i64 false) (.lit ⟨.i64, false, bits⟩)).eval env =
      decide (k < n) := by
  dsimp only [SymBool.eval]
  rw [eval_var_u64 hn hEnv, eval_lit_u64 env bits k hk hBits, evalBinOpComp_eq]
  rw [(evalBinOp_cmp_eq .i64 false (BitVec.ofNat 128 n) (BitVec.ofNat 128 k)).2.2.2.2.1]
  dsimp only
  rw [decodeScalar_unsigned_of_lt (nat_lt_u64_toNat n hn),
      decodeScalar_unsigned_of_lt (nat_lt_u64_toNat k hk),
      u64_ofNat_toNat n hn, u64_ofNat_toNat k hk]
  cases Nat.lt_or_ge k n with
  | inl h =>
    rw [decide_eq_true h, decide_eq_true ((Anneal.InitLemmas.int_ofNat_lt_iff k n).mpr h)]
  | inr h =>
    have hNot : ¬ (k < n) := Nat.not_lt_of_ge h
    rw [decide_eq_false hNot,
        decide_eq_false (fun hi => hNot ((Anneal.InitLemmas.int_ofNat_lt_iff k n).mp hi))]

private theorem eval_cmp_u64_eq {env : SymEnv} {idx n k : Nat} {bits : BitVec 128}
    (hn : n < Spec.U64_MOD) (hk : k < Spec.U64_MOD)
    (hEnv : env idx = Spec.u64Val n) (hBits : bits.toNat = k) :
    (SymBool.cmp .eq (.var idx .i64 false) (.lit ⟨.i64, false, bits⟩)).eval env =
      (Int.ofNat n == Int.ofNat k) := by
  dsimp only [SymBool.eval]
  rw [eval_var_u64 hn hEnv, eval_lit_u64 env bits k hk hBits, evalBinOpComp_eq]
  rw [(evalBinOp_cmp_eq .i64 false (BitVec.ofNat 128 n) (BitVec.ofNat 128 k)).1]
  dsimp only
  rw [decodeScalar_unsigned_of_lt (nat_lt_u64_toNat n hn),
      decodeScalar_unsigned_of_lt (nat_lt_u64_toNat k hk),
      u64_ofNat_toNat n hn, u64_ofNat_toNat k hk]

private theorem eval_cmp_u64_ne {env : SymEnv} {idx n k : Nat} {bits : BitVec 128}
    (hn : n < Spec.U64_MOD) (hk : k < Spec.U64_MOD)
    (hEnv : env idx = Spec.u64Val n) (hBits : bits.toNat = k) :
    (SymBool.cmp .ne (.var idx .i64 false) (.lit ⟨.i64, false, bits⟩)).eval env =
      !(Int.ofNat n == Int.ofNat k) := by
  dsimp only [SymBool.eval]
  rw [eval_var_u64 hn hEnv, eval_lit_u64 env bits k hk hBits, evalBinOpComp_eq]
  rw [(evalBinOp_cmp_eq .i64 false (BitVec.ofNat 128 n) (BitVec.ofNat 128 k)).2.1]
  dsimp only
  rw [decodeScalar_unsigned_of_lt (nat_lt_u64_toNat n hn),
      decodeScalar_unsigned_of_lt (nat_lt_u64_toNat k hk),
      u64_ofNat_toNat n hn, u64_ofNat_toNat k hk]
  rfl

private theorem eval_cmp_u8_eq {env : SymEnv} {idx n k : Nat} {bits : BitVec 128}
    (hn : n < 256) (hk : k < 256)
    (hEnv : env idx = Spec.u8Val n) (hBits : bits.toNat = k) :
    (SymBool.cmp .eq (.var idx .i8 false) (.lit ⟨.i8, false, bits⟩)).eval env =
      (Int.ofNat n == Int.ofNat k) := by
  dsimp only [SymBool.eval]
  rw [eval_var_u8 hn hEnv, eval_lit_u8 env bits k hk hBits, evalBinOpComp_eq]
  rw [(evalBinOp_cmp_eq .i8 false (BitVec.ofNat 128 n) (BitVec.ofNat 128 k)).1]
  dsimp only
  rw [decodeScalar_unsigned_of_lt (nat_lt_256_toNat n hn),
      decodeScalar_unsigned_of_lt (nat_lt_256_toNat k hk),
      u8_ofNat_toNat n hn, u8_ofNat_toNat k hk]

private theorem eval_cmp_u8_ne {env : SymEnv} {idx n k : Nat} {bits : BitVec 128}
    (hn : n < 256) (hk : k < 256)
    (hEnv : env idx = Spec.u8Val n) (hBits : bits.toNat = k) :
    (SymBool.cmp .ne (.var idx .i8 false) (.lit ⟨.i8, false, bits⟩)).eval env =
      !(Int.ofNat n == Int.ofNat k) := by
  dsimp only [SymBool.eval]
  rw [eval_var_u8 hn hEnv, eval_lit_u8 env bits k hk hBits, evalBinOpComp_eq]
  rw [(evalBinOp_cmp_eq .i8 false (BitVec.ofNat 128 n) (BitVec.ofNat 128 k)).2.1]
  dsimp only
  rw [decodeScalar_unsigned_of_lt (nat_lt_256_toNat n hn),
      decodeScalar_unsigned_of_lt (nat_lt_256_toNat k hk),
      u8_ofNat_toNat n hn, u8_ofNat_toNat k hk]
  rfl

-- Atom matchers
private noncomputable def atomLtU64 (idx k : Nat) : SymBool → Bool
  | .cmp .lt (.var i .i64 false) (.lit ⟨.i64, false, bits⟩) =>
      Nat.beq i idx && Nat.beq bits.toNat k
  | _ => false

private noncomputable def atomNotLtU64 (idx k : Nat) : SymBool → Bool
  | .not (.cmp .lt (.var i .i64 false) (.lit ⟨.i64, false, bits⟩)) =>
      Nat.beq i idx && Nat.beq bits.toNat k
  | _ => false

private noncomputable def atomLeU64 (idx k : Nat) : SymBool → Bool
  | .cmp .le (.var i .i64 false) (.lit ⟨.i64, false, bits⟩) =>
      Nat.beq i idx && Nat.beq bits.toNat k
  | _ => false

private noncomputable def atomNotLeU64 (idx k : Nat) : SymBool → Bool
  | .not (.cmp .le (.var i .i64 false) (.lit ⟨.i64, false, bits⟩)) =>
      Nat.beq i idx && Nat.beq bits.toNat k
  | _ => false

private noncomputable def atomGtU64 (idx k : Nat) : SymBool → Bool
  | .cmp .gt (.var i .i64 false) (.lit ⟨.i64, false, bits⟩) =>
      Nat.beq i idx && Nat.beq bits.toNat k
  | _ => false

private noncomputable def atomNotGtU64 (idx k : Nat) : SymBool → Bool
  | .not (.cmp .gt (.var i .i64 false) (.lit ⟨.i64, false, bits⟩)) =>
      Nat.beq i idx && Nat.beq bits.toNat k
  | _ => false

private noncomputable def atomEqU64 (idx k : Nat) : SymBool → Bool
  | .cmp .eq (.var i .i64 false) (.lit ⟨.i64, false, bits⟩) =>
      Nat.beq i idx && Nat.beq bits.toNat k
  | _ => false

private noncomputable def atomNotEqU64 (idx k : Nat) : SymBool → Bool
  | .not (.cmp .eq (.var i .i64 false) (.lit ⟨.i64, false, bits⟩)) =>
      Nat.beq i idx && Nat.beq bits.toNat k
  | .cmp .ne (.var i .i64 false) (.lit ⟨.i64, false, bits⟩) =>
      Nat.beq i idx && Nat.beq bits.toNat k
  | _ => false

private noncomputable def atomEqU8 (idx k : Nat) : SymBool → Bool
  | .cmp .eq (.var i .i8 false) (.lit ⟨.i8, false, bits⟩) =>
      Nat.beq i idx && Nat.beq bits.toNat k
  | _ => false

private noncomputable def atomNotEqU8 (idx k : Nat) : SymBool → Bool
  | .not (.cmp .eq (.var i .i8 false) (.lit ⟨.i8, false, bits⟩)) =>
      Nat.beq i idx && Nat.beq bits.toNat k
  | .cmp .ne (.var i .i8 false) (.lit ⟨.i8, false, bits⟩) =>
      Nat.beq i idx && Nat.beq bits.toNat k
  | _ => false

-- Soundness of each atom matcher
private theorem hasAtom_ltU64 {pc : SymBool} {env : SymEnv} {idx n k : Nat}
    (hn : n < Spec.U64_MOD) (hk : k < Spec.U64_MOD)
    (hEnv : env idx = Spec.u64Val n)
    (hHas : hasAtom pc (atomLtU64 idx k) = true) (hEv : pc.eval env = true) :
    n < k := by
  let ⟨a, ha, haEv⟩ := hasAtom_sound hHas hEv
  cases a with
  | cmp op l r =>
    cases op <;> try cases ha
    cases l with
    | var i w s =>
      cases w <;> try cases ha
      cases s <;> try cases ha
      cases r with
      | lit sv =>
        cases sv with
        | mk rw rs bits =>
          cases rw <;> try cases ha
          cases rs <;> try cases ha
          dsimp only [atomLtU64] at ha
          have hi := Nat.eq_of_beq_eq_true (Anneal.InitLemmas.bool_and_left ha)
          have hb := Nat.eq_of_beq_eq_true (Anneal.InitLemmas.bool_and_right ha)
          subst hi
          rw [eval_cmp_u64_lt hn hk hEnv hb] at haEv
          exact of_decide_eq_true haEv
      | _ => cases ha
    | _ => cases ha
  | _ => cases ha

private theorem hasAtom_notLtU64 {pc : SymBool} {env : SymEnv} {idx n k : Nat}
    (hn : n < Spec.U64_MOD) (hk : k < Spec.U64_MOD)
    (hEnv : env idx = Spec.u64Val n)
    (hHas : hasAtom pc (atomNotLtU64 idx k) = true) (hEv : pc.eval env = true) :
    k ≤ n := by
  let ⟨a, ha, haEv⟩ := hasAtom_sound hHas hEv
  cases a with
  | not inner =>
    cases inner with
    | cmp op l r =>
      cases op <;> try cases ha
      cases l with
      | var i w s =>
        cases w <;> try cases ha
        cases s <;> try cases ha
        cases r with
        | lit sv =>
          cases sv with
          | mk rw rs bits =>
            cases rw <;> try cases ha
            cases rs <;> try cases ha
            dsimp only [atomNotLtU64] at ha
            have hi := Nat.eq_of_beq_eq_true (Anneal.InitLemmas.bool_and_left ha)
            have hb := Nat.eq_of_beq_eq_true (Anneal.InitLemmas.bool_and_right ha)
            subst hi
            change !((SymBool.cmp .lt (.var i .i64 false) (.lit ⟨.i64, false, bits⟩)).eval env) = true at haEv
            have hF := Anneal.InitLemmas.bool_not_true_eq_false haEv
            rw [eval_cmp_u64_lt hn hk hEnv hb] at hF
            exact nat_le_of_not_lt (of_decide_eq_false hF)
        | _ => cases ha
      | _ => cases ha
    | _ => cases ha
  | _ => cases ha

private theorem hasAtom_leU64 {pc : SymBool} {env : SymEnv} {idx n k : Nat}
    (hn : n < Spec.U64_MOD) (hk : k < Spec.U64_MOD)
    (hEnv : env idx = Spec.u64Val n)
    (hHas : hasAtom pc (atomLeU64 idx k) = true) (hEv : pc.eval env = true) :
    n ≤ k := by
  let ⟨a, ha, haEv⟩ := hasAtom_sound hHas hEv
  cases a with
  | cmp op l r =>
    cases op <;> try cases ha
    cases l with
    | var i w s =>
      cases w <;> try cases ha
      cases s <;> try cases ha
      cases r with
      | lit sv =>
        cases sv with
        | mk rw rs bits =>
          cases rw <;> try cases ha
          cases rs <;> try cases ha
          dsimp only [atomLeU64] at ha
          have hi := Nat.eq_of_beq_eq_true (Anneal.InitLemmas.bool_and_left ha)
          have hb := Nat.eq_of_beq_eq_true (Anneal.InitLemmas.bool_and_right ha)
          subst hi
          rw [eval_cmp_u64_le hn hk hEnv hb] at haEv
          exact of_decide_eq_true haEv
      | _ => cases ha
    | _ => cases ha
  | _ => cases ha

private theorem hasAtom_notLeU64 {pc : SymBool} {env : SymEnv} {idx n k : Nat}
    (hn : n < Spec.U64_MOD) (hk : k < Spec.U64_MOD)
    (hEnv : env idx = Spec.u64Val n)
    (hHas : hasAtom pc (atomNotLeU64 idx k) = true) (hEv : pc.eval env = true) :
    k < n := by
  let ⟨a, ha, haEv⟩ := hasAtom_sound hHas hEv
  cases a with
  | not inner =>
    cases inner with
    | cmp op l r =>
      cases op <;> try cases ha
      cases l with
      | var i w s =>
        cases w <;> try cases ha
        cases s <;> try cases ha
        cases r with
        | lit sv =>
          cases sv with
          | mk rw rs bits =>
            cases rw <;> try cases ha
            cases rs <;> try cases ha
            dsimp only [atomNotLeU64] at ha
            have hi := Nat.eq_of_beq_eq_true (Anneal.InitLemmas.bool_and_left ha)
            have hb := Nat.eq_of_beq_eq_true (Anneal.InitLemmas.bool_and_right ha)
            subst hi
            change !((SymBool.cmp .le (.var i .i64 false) (.lit ⟨.i64, false, bits⟩)).eval env) = true at haEv
            have hF := Anneal.InitLemmas.bool_not_true_eq_false haEv
            rw [eval_cmp_u64_le hn hk hEnv hb] at hF
            exact nat_lt_of_not_le (of_decide_eq_false hF)
        | _ => cases ha
      | _ => cases ha
    | _ => cases ha
  | _ => cases ha

private theorem hasAtom_gtU64 {pc : SymBool} {env : SymEnv} {idx n k : Nat}
    (hn : n < Spec.U64_MOD) (hk : k < Spec.U64_MOD)
    (hEnv : env idx = Spec.u64Val n)
    (hHas : hasAtom pc (atomGtU64 idx k) = true) (hEv : pc.eval env = true) :
    k < n := by
  let ⟨a, ha, haEv⟩ := hasAtom_sound hHas hEv
  cases a with
  | cmp op l r =>
    cases op <;> try cases ha
    cases l with
    | var i w s =>
      cases w <;> try cases ha
      cases s <;> try cases ha
      cases r with
      | lit sv =>
        cases sv with
        | mk rw rs bits =>
          cases rw <;> try cases ha
          cases rs <;> try cases ha
          dsimp only [atomGtU64] at ha
          have hi := Nat.eq_of_beq_eq_true (Anneal.InitLemmas.bool_and_left ha)
          have hb := Nat.eq_of_beq_eq_true (Anneal.InitLemmas.bool_and_right ha)
          subst hi
          rw [eval_cmp_u64_gt hn hk hEnv hb] at haEv
          exact of_decide_eq_true haEv
      | _ => cases ha
    | _ => cases ha
  | _ => cases ha

private theorem hasAtom_notGtU64 {pc : SymBool} {env : SymEnv} {idx n k : Nat}
    (hn : n < Spec.U64_MOD) (hk : k < Spec.U64_MOD)
    (hEnv : env idx = Spec.u64Val n)
    (hHas : hasAtom pc (atomNotGtU64 idx k) = true) (hEv : pc.eval env = true) :
    n ≤ k := by
  let ⟨a, ha, haEv⟩ := hasAtom_sound hHas hEv
  cases a with
  | not inner =>
    cases inner with
    | cmp op l r =>
      cases op <;> try cases ha
      cases l with
      | var i w s =>
        cases w <;> try cases ha
        cases s <;> try cases ha
        cases r with
        | lit sv =>
          cases sv with
          | mk rw rs bits =>
            cases rw <;> try cases ha
            cases rs <;> try cases ha
            dsimp only [atomNotGtU64] at ha
            have hi := Nat.eq_of_beq_eq_true (Anneal.InitLemmas.bool_and_left ha)
            have hb := Nat.eq_of_beq_eq_true (Anneal.InitLemmas.bool_and_right ha)
            subst hi
            change !((SymBool.cmp .gt (.var i .i64 false) (.lit ⟨.i64, false, bits⟩)).eval env) = true at haEv
            have hF := Anneal.InitLemmas.bool_not_true_eq_false haEv
            rw [eval_cmp_u64_gt hn hk hEnv hb] at hF
            exact nat_le_of_not_lt (of_decide_eq_false hF)
        | _ => cases ha
      | _ => cases ha
    | _ => cases ha
  | _ => cases ha

private theorem hasAtom_eqU64 {pc : SymBool} {env : SymEnv} {idx n k : Nat}
    (hn : n < Spec.U64_MOD) (hk : k < Spec.U64_MOD)
    (hEnv : env idx = Spec.u64Val n)
    (hHas : hasAtom pc (atomEqU64 idx k) = true) (hEv : pc.eval env = true) :
    n = k := by
  let ⟨a, ha, haEv⟩ := hasAtom_sound hHas hEv
  cases a with
  | cmp op l r =>
    cases op <;> try cases ha
    cases l with
    | var i w s =>
      cases w <;> try cases ha
      cases s <;> try cases ha
      cases r with
      | lit sv =>
        cases sv with
        | mk rw rs bits =>
          cases rw <;> try cases ha
          cases rs <;> try cases ha
          dsimp only [atomEqU64] at ha
          have hi := Nat.eq_of_beq_eq_true (Anneal.InitLemmas.bool_and_left ha)
          have hb := Nat.eq_of_beq_eq_true (Anneal.InitLemmas.bool_and_right ha)
          subst hi
          rw [eval_cmp_u64_eq hn hk hEnv hb] at haEv
          exact (int_ofNat_beq_true_iff n k).mp haEv
      | _ => cases ha
    | _ => cases ha
  | _ => cases ha

private theorem hasAtom_notEqU64 {pc : SymBool} {env : SymEnv} {idx n k : Nat}
    (hn : n < Spec.U64_MOD) (hk : k < Spec.U64_MOD)
    (hEnv : env idx = Spec.u64Val n)
    (hHas : hasAtom pc (atomNotEqU64 idx k) = true) (hEv : pc.eval env = true) :
    n ≠ k := by
  let ⟨a, ha, haEv⟩ := hasAtom_sound hHas hEv
  cases a with
  | not inner =>
    cases inner with
    | cmp op l r =>
      cases op <;> try cases ha
      cases l with
      | var i w s =>
        cases w <;> try cases ha
        cases s <;> try cases ha
        cases r with
        | lit sv =>
          cases sv with
          | mk rw rs bits =>
            cases rw <;> try cases ha
            cases rs <;> try cases ha
            dsimp only [atomNotEqU64] at ha
            have hi := Nat.eq_of_beq_eq_true (Anneal.InitLemmas.bool_and_left ha)
            have hb := Nat.eq_of_beq_eq_true (Anneal.InitLemmas.bool_and_right ha)
            subst hi
            change !((SymBool.cmp .eq (.var i .i64 false) (.lit ⟨.i64, false, bits⟩)).eval env) = true at haEv
            have hF := Anneal.InitLemmas.bool_not_true_eq_false haEv
            rw [eval_cmp_u64_eq hn hk hEnv hb] at hF
            exact (int_ofNat_beq_false_iff n k).mp hF
        | _ => cases ha
      | _ => cases ha
    | _ => cases ha
  | cmp op l r =>
    cases op <;> try cases ha
    cases l with
    | var i w s =>
      cases w <;> try cases ha
      cases s <;> try cases ha
      cases r with
      | lit sv =>
        cases sv with
        | mk rw rs bits =>
          cases rw <;> try cases ha
          cases rs <;> try cases ha
          dsimp only [atomNotEqU64] at ha
          have hi := Nat.eq_of_beq_eq_true (Anneal.InitLemmas.bool_and_left ha)
          have hb := Nat.eq_of_beq_eq_true (Anneal.InitLemmas.bool_and_right ha)
          subst hi
          rw [eval_cmp_u64_ne hn hk hEnv hb] at haEv
          exact (int_ofNat_beq_false_iff n k).mp (Anneal.InitLemmas.bool_not_true_eq_false haEv)
      | _ => cases ha
    | _ => cases ha
  | _ => cases ha

private theorem hasAtom_eqU8 {pc : SymBool} {env : SymEnv} {idx n k : Nat}
    (hn : n < 256) (hk : k < 256)
    (hEnv : env idx = Spec.u8Val n)
    (hHas : hasAtom pc (atomEqU8 idx k) = true) (hEv : pc.eval env = true) :
    n = k := by
  let ⟨a, ha, haEv⟩ := hasAtom_sound hHas hEv
  cases a with
  | cmp op l r =>
    cases op <;> try cases ha
    cases l with
    | var i w s =>
      cases w <;> try cases ha
      cases s <;> try cases ha
      cases r with
      | lit sv =>
        cases sv with
        | mk rw rs bits =>
          cases rw <;> try cases ha
          cases rs <;> try cases ha
          dsimp only [atomEqU8] at ha
          have hi := Nat.eq_of_beq_eq_true (Anneal.InitLemmas.bool_and_left ha)
          have hb := Nat.eq_of_beq_eq_true (Anneal.InitLemmas.bool_and_right ha)
          subst hi
          rw [eval_cmp_u8_eq hn hk hEnv hb] at haEv
          exact (int_ofNat_beq_true_iff n k).mp haEv
      | _ => cases ha
    | _ => cases ha
  | _ => cases ha

private theorem hasAtom_notEqU8 {pc : SymBool} {env : SymEnv} {idx n k : Nat}
    (hn : n < 256) (hk : k < 256)
    (hEnv : env idx = Spec.u8Val n)
    (hHas : hasAtom pc (atomNotEqU8 idx k) = true) (hEv : pc.eval env = true) :
    n ≠ k := by
  let ⟨a, ha, haEv⟩ := hasAtom_sound hHas hEv
  cases a with
  | not inner =>
    cases inner with
    | cmp op l r =>
      cases op <;> try cases ha
      cases l with
      | var i w s =>
        cases w <;> try cases ha
        cases s <;> try cases ha
        cases r with
        | lit sv =>
          cases sv with
          | mk rw rs bits =>
            cases rw <;> try cases ha
            cases rs <;> try cases ha
            dsimp only [atomNotEqU8] at ha
            have hi := Nat.eq_of_beq_eq_true (Anneal.InitLemmas.bool_and_left ha)
            have hb := Nat.eq_of_beq_eq_true (Anneal.InitLemmas.bool_and_right ha)
            subst hi
            change !((SymBool.cmp .eq (.var i .i8 false) (.lit ⟨.i8, false, bits⟩)).eval env) = true at haEv
            have hF := Anneal.InitLemmas.bool_not_true_eq_false haEv
            rw [eval_cmp_u8_eq hn hk hEnv hb] at hF
            exact (int_ofNat_beq_false_iff n k).mp hF
        | _ => cases ha
      | _ => cases ha
    | _ => cases ha
  | cmp op l r =>
    cases op <;> try cases ha
    cases l with
    | var i w s =>
      cases w <;> try cases ha
      cases s <;> try cases ha
      cases r with
      | lit sv =>
        cases sv with
        | mk rw rs bits =>
          cases rw <;> try cases ha
          cases rs <;> try cases ha
          dsimp only [atomNotEqU8] at ha
          have hi := Nat.eq_of_beq_eq_true (Anneal.InitLemmas.bool_and_left ha)
          have hb := Nat.eq_of_beq_eq_true (Anneal.InitLemmas.bool_and_right ha)
          subst hi
          rw [eval_cmp_u8_ne hn hk hEnv hb] at haEv
          exact (int_ofNat_beq_false_iff n k).mp (Anneal.InitLemmas.bool_not_true_eq_false haEv)
      | _ => cases ha
    | _ => cases ha
  | _ => cases ha

-- Return-value matchers
private noncomputable def isValU8 (k : Nat) : SymVal → Bool
  | .conc (.scalar ⟨.i8, false, bits⟩) => Nat.beq bits.toNat k
  | .scalar (.lit ⟨.i8, false, bits⟩) => Nat.beq bits.toNat k
  | _ => false

private theorem isValU8_eval {v : SymVal} {k : Nat} (hk : k < 256)
    (h : isValU8 k v = true) (env : SymEnv) :
    v.eval env = Spec.u8Val k := by
  cases v with
  | conc c =>
    cases c with
    | scalar sv =>
      cases sv with
      | mk w s bits =>
        cases w <;> try cases h
        cases s <;> try cases h
        dsimp only [isValU8] at h
        have hEq := Nat.eq_of_beq_eq_true h
        have hBv : bits = BitVec.ofNat 128 k := by
          rw [← hEq]; exact (bv_ofNat_toNat bits).symm
        dsimp only [SymVal.eval, Spec.u8Val]
        rw [hBv]
    | _ => cases h
  | scalar sc =>
    cases sc with
    | lit sv =>
      cases sv with
      | mk w s bits =>
        cases w <;> try cases h
        cases s <;> try cases h
        dsimp only [isValU8] at h
        have hEq := Nat.eq_of_beq_eq_true h
        dsimp only [SymVal.eval]
        rw [eval_lit_u8 env bits k hk hEq]
        rfl
    | _ => cases h
  | _ => cases h

private noncomputable def isValU64 (k : Nat) : SymVal → Bool
  | .conc (.scalar ⟨.i64, false, bits⟩) => Nat.beq bits.toNat k
  | .scalar (.lit ⟨.i64, false, bits⟩) => Nat.beq bits.toNat k
  | _ => false

private theorem isValU64_eval {v : SymVal} {k : Nat} (hk : k < Spec.U64_MOD)
    (h : isValU64 k v = true) (env : SymEnv) :
    v.eval env = Spec.u64Val k := by
  cases v with
  | conc c =>
    cases c with
    | scalar sv =>
      cases sv with
      | mk w s bits =>
        cases w <;> try cases h
        cases s <;> try cases h
        dsimp only [isValU64] at h
        have hEq := Nat.eq_of_beq_eq_true h
        have hBv : bits = BitVec.ofNat 128 k := by
          rw [← hEq]; exact (bv_ofNat_toNat bits).symm
        dsimp only [SymVal.eval, Spec.u64Val]
        rw [hBv]
    | _ => cases h
  | scalar sc =>
    cases sc with
    | lit sv =>
      cases sv with
      | mk w s bits =>
        cases w <;> try cases h
        cases s <;> try cases h
        dsimp only [isValU64] at h
        have hEq := Nat.eq_of_beq_eq_true h
        dsimp only [SymVal.eval]
        rw [eval_lit_u64 env bits k hk hEq]
        rfl
    | _ => cases h
  | _ => cases h

private noncomputable def isValAddU64 (idx d : Nat) : SymVal → Bool
  | .scalar (.binOp .add (.var i .i64 false) (.lit ⟨.i64, false, bits⟩)) =>
      Nat.beq i idx && Nat.beq bits.toNat d
  | _ => false

private theorem isValAddU64_eval {v : SymVal} {env : SymEnv} {idx n d : Nat}
    (hn : n < Spec.U64_MOD) (hd : d < Spec.U64_MOD) (hSum : n + d < Spec.U64_MOD)
    (hEnv : env idx = Spec.u64Val n) (h : isValAddU64 idx d v = true) :
    v.eval env = Spec.u64Val (n + d) := by
  have hModEq : intWidthModulus .i64 = Spec.U64_MOD := rfl
  cases v with
  | scalar sc =>
    cases sc with
    | binOp op l r =>
      cases op <;> try cases h
      cases l with
      | var i w s =>
        cases w <;> try cases h
        cases s <;> try cases h
        cases r with
        | lit sv =>
          cases sv with
          | mk rw rs bits =>
            cases rw <;> try cases h
            cases rs <;> try cases h
            dsimp only [isValAddU64] at h
            have hi := Nat.eq_of_beq_eq_true (Anneal.InitLemmas.bool_and_left h)
            have hb := Nat.eq_of_beq_eq_true (Anneal.InitLemmas.bool_and_right h)
            subst hi
            change Val.scalar
              (match evalBinOpComp .add
                  (.scalar ((SymScalar.var i .i64 false).eval env))
                  (.scalar ((SymScalar.lit ⟨.i64, false, bits⟩).eval env)) with
                | .ok (.scalar sv) => sv
                | _ => ⟨.i64, false, BitVec.ofNat 128 0⟩) = Spec.u64Val (n + d)
            rw [eval_var_u64 hn hEnv, eval_lit_u64 env bits d hd hb, evalBinOpComp_eq]
            rw [evalBinOp_add_unsigned_eq .i64 (nat_lt_u64_toNat n hn) (nat_lt_u64_toNat d hd)]
            dsimp only
            rw [u64_ofNat_toNat n hn, u64_ofNat_toNat d hd, hModEq]
            rw [Anneal.InitLemmas.nat_mod_eq_of_lt hSum]
            rfl
        | _ => cases h
      | _ => cases h
    | _ => cases h
  | _ => cases h

private noncomputable def isValSubU64 (idx d : Nat) : SymVal → Bool
  | .scalar (.binOp .sub (.var i .i64 false) (.lit ⟨.i64, false, bits⟩)) =>
      Nat.beq i idx && Nat.beq bits.toNat d
  | _ => false

private theorem isValSubU64_eval {v : SymVal} {env : SymEnv} {idx n d : Nat}
    (hn : n < Spec.U64_MOD) (hLe : d ≤ n)
    (hEnv : env idx = Spec.u64Val n) (h : isValSubU64 idx d v = true) :
    v.eval env = Spec.u64Val (n - d) := by
  have hd : d < Spec.U64_MOD := Nat.lt_of_le_of_lt hLe hn
  have hModEq : intWidthModulus .i64 = Spec.U64_MOD := rfl
  cases v with
  | scalar sc =>
    cases sc with
    | binOp op l r =>
      cases op <;> try cases h
      cases l with
      | var i w s =>
        cases w <;> try cases h
        cases s <;> try cases h
        cases r with
        | lit sv =>
          cases sv with
          | mk rw rs bits =>
            cases rw <;> try cases h
            cases rs <;> try cases h
            dsimp only [isValSubU64] at h
            have hi := Nat.eq_of_beq_eq_true (Anneal.InitLemmas.bool_and_left h)
            have hb := Nat.eq_of_beq_eq_true (Anneal.InitLemmas.bool_and_right h)
            subst hi
            change Val.scalar
              (match evalBinOpComp .sub
                  (.scalar ((SymScalar.var i .i64 false).eval env))
                  (.scalar ((SymScalar.lit ⟨.i64, false, bits⟩).eval env)) with
                | .ok (.scalar sv) => sv
                | _ => ⟨.i64, false, BitVec.ofNat 128 0⟩) = Spec.u64Val (n - d)
            rw [eval_var_u64 hn hEnv, eval_lit_u64 env bits d hd hb, evalBinOpComp_eq]
            rw [evalBinOp_sub_unsigned_eq .i64 (nat_lt_u64_toNat n hn) (nat_lt_u64_toNat d hd)]
            dsimp only
            rw [u64_ofNat_toNat n hn, u64_ofNat_toNat d hd, hModEq]
            rw [mod_add_sub_cancel hLe hn]
            rfl
        | _ => cases h
      | _ => cases h
    | _ => cases h
  | _ => cases h

/-! ## Concrete `u8` Chunking Helpers (`checkAll4` & `checkAll8`) -/

private noncomputable def isRetBoolRes (r : SymRes) (expected : Bool) : Bool :=
  match r with
  | .ret (.conc (.bool b)) => b == expected
  | _ => false

private theorem isRetBoolRes_sound {r : SymRes} {expected : Bool}
    (h : isRetBoolRes r expected = true) : r = .ret (.conc (.bool expected)) := by
  cases r with
  | step _ => cases h
  | stuck => cases h
  | ret v =>
    cases v with
    | conc c =>
      cases c with
      | bool b =>
        dsimp only [isRetBoolRes] at h
        cases b <;> cases expected <;> first | rfl | cases h
      | _ => cases h
    | _ => cases h

private theorem checkAll4 (f : Nat → Bool)
    (h0 : natAllFrom 0 64 f = true)   (h1 : natAllFrom 64 64 f = true)
    (h2 : natAllFrom 128 64 f = true) (h3 : natAllFrom 192 64 f = true)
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

private theorem checkAll8 (f : Nat → Bool)
    (h0 : natAllFrom 0 32 f = true)   (h1 : natAllFrom 32 32 f = true)
    (h2 : natAllFrom 64 32 f = true)  (h3 : natAllFrom 96 32 f = true)
    (h4 : natAllFrom 128 32 f = true) (h5 : natAllFrom 160 32 f = true)
    (h6 : natAllFrom 192 32 f = true) (h7 : natAllFrom 224 32 f = true)
    {n : Nat} (hn : n < 256) : f n = true := by
  cases Nat.lt_or_ge n 128 with
  | inl h128 =>
    cases Nat.lt_or_ge n 64 with
    | inl h64 =>
      cases Nat.lt_or_ge n 32 with
      | inl h32 => exact natAllFrom_sound h0 (Nat.zero_le n) h32
      | inr h32 => exact natAllFrom_sound h1 h32 h64
    | inr h64 =>
      cases Nat.lt_or_ge n 96 with
      | inl h96 => exact natAllFrom_sound h2 h64 h96
      | inr h96 => exact natAllFrom_sound h3 h96 h128
  | inr h128 =>
    cases Nat.lt_or_ge n 192 with
    | inl h192 =>
      cases Nat.lt_or_ge n 160 with
      | inl h160 => exact natAllFrom_sound h4 h128 h160
      | inr h160 => exact natAllFrom_sound h5 h160 h192
    | inr h192 =>
      cases Nat.lt_or_ge n 224 with
      | inl h224 => exact natAllFrom_sound h6 h192 h224
      | inr h224 => exact natAllFrom_sound h7 h224 hn

/-! ## Body 0 (`is_crockford_char`) — Law 1 & `BodyVerified` -/

private noncomputable def checkCrockford (b : Nat) : Bool :=
  isRetBoolRes
    (symRunSteps Captured.body_0 40 (symEntry Captured.body_0 [.conc (Spec.u8Val b)]))
    (Spec.isCrockfordByteSpec b)

private theorem checkCrockford_0 : natAllFrom 0 32 checkCrockford = true := rfl
private theorem checkCrockford_32 : natAllFrom 32 32 checkCrockford = true := rfl
private theorem checkCrockford_64 : natAllFrom 64 32 checkCrockford = true := rfl
private theorem checkCrockford_96 : natAllFrom 96 32 checkCrockford = true := rfl
private theorem checkCrockford_128 : natAllFrom 128 32 checkCrockford = true := rfl
private theorem checkCrockford_160 : natAllFrom 160 32 checkCrockford = true := rfl
private theorem checkCrockford_192 : natAllFrom 192 32 checkCrockford = true := rfl
private theorem checkCrockford_224 : natAllFrom 224 32 checkCrockford = true := rfl

private theorem crockford_excluded_false {b : Nat}
    (hEx : b = 73 ∨ b = 76 ∨ b = 79 ∨ b = 85 ∨ (97 ≤ b ∧ b ≤ 122) ∨ 128 ≤ b) :
    Spec.isCrockfordByteSpec b = false := by
  have hGt90 (h : 90 < b) : Spec.isCrockfordByteSpec b = false := by
    unfold Spec.isCrockfordByteSpec
    have h57 : Nat.ble b 57 = false :=
      (Anneal.InitLemmas.nat_ble_false_iff b 57).mpr (Nat.lt_trans (by decide) h)
    have h72 : Nat.ble b 72 = false :=
      (Anneal.InitLemmas.nat_ble_false_iff b 72).mpr (Nat.lt_trans (by decide) h)
    have h75 : Nat.ble b 75 = false :=
      (Anneal.InitLemmas.nat_ble_false_iff b 75).mpr (Nat.lt_trans (by decide) h)
    have h78 : Nat.ble b 78 = false :=
      (Anneal.InitLemmas.nat_ble_false_iff b 78).mpr (Nat.lt_trans (by decide) h)
    have h84 : Nat.ble b 84 = false :=
      (Anneal.InitLemmas.nat_ble_false_iff b 84).mpr (Nat.lt_trans (by decide) h)
    have h90 : Nat.ble b 90 = false :=
      (Anneal.InitLemmas.nat_ble_false_iff b 90).mpr h
    rw [h57, h72, h75, h78, h84, h90]
    cases Nat.ble 48 b <;> cases Nat.ble 65 b <;> cases Nat.ble 74 b <;>
      cases Nat.ble 77 b <;> cases Nat.ble 80 b <;> cases Nat.ble 86 b <;> rfl
  cases hEx with
  | inl h73 => subst h73; rfl
  | inr h1 =>
    cases h1 with
    | inl h76 => subst h76; rfl
    | inr h2 =>
      cases h2 with
      | inl h79 => subst h79; rfl
      | inr h3 =>
        cases h3 with
        | inl h85 => subst h85; rfl
        | inr h4 =>
          cases h4 with
          | inl hLo => exact hGt90 (Nat.lt_of_lt_of_le (by decide) hLo.1)
          | inr hHi => exact hGt90 (Nat.lt_of_lt_of_le (by decide) hHi)

private theorem law1_crockford (b : Nat) (hb : b < 256) :
    Spec.returnsTotal (entryProgForBody Captured.program 0) [Spec.u8Val b]
      (Spec.retBool (Spec.isCrockfordByteSpec b)) ∧
    ((b = 73 ∨ b = 76 ∨ b = 79 ∨ b = 85 ∨ (97 ≤ b ∧ b ≤ 122) ∨ 128 ≤ b) →
      Spec.returnsTotal (entryProgForBody Captured.program 0) [Spec.u8Val b]
        (Spec.retBool false)) := by
  have hRun := isRetBoolRes_sound
    (checkAll8 checkCrockford checkCrockford_0 checkCrockford_32
      checkCrockford_64 checkCrockford_96 checkCrockford_128 checkCrockford_160
      checkCrockford_192 checkCrockford_224 hb)
  have hValid := valid_u8_1 Captured.body_0 rfl hb
  have hB := symRunSteps_entry_behavior (p := Captured.program) (defId := 0)
    (args := [.conc (Spec.u8Val b)]) rfl rfl (env1 (Spec.u8Val 0)) hValid hRun
  have hExact : Spec.returnsTotal (entryProgForBody Captured.program 0) [Spec.u8Val b]
      (Spec.retBool (Spec.isCrockfordByteSpec b)) := ⟨hB.2.2.2.2, hB.2.2.2.1, hB.2.2.1⟩
  refine ⟨hExact, fun hEx => ?_⟩
  rw [crockford_excluded_false hEx] at hExact
  exact hExact

private theorem body0_verified :
    BodyVerified Captured.program 0 Captured.body_0
      (Spec.specs.safety Captured.body_0.identity) := by
  refine ⟨rfl, rfl, ?_⟩
  intro args hValid _
  have hMatch : checkArgsMatch args [.int .i8 false] = true := hValid
  let ⟨v0, rest, hArgs, hV0, hRest⟩ := checkArgsMatch_cons_iff.mp hMatch
  cases rest with
  | cons _ _ => cases hRest
  | nil =>
    subst hArgs
    let ⟨b, hb, hv0⟩ := u8_of_checkVal hV0
    subst hv0
    exact (law1_crockford b hb).1.1.1

/-! ## Body 1 (`classify_mux_frame_len`) — Law 2 -/

private noncomputable def predBody1 (lf : SymBool × SymVal) : Bool :=
  (hasAtom lf.1 (atomLtU64 0 5) && isValU8 1 lf.2) ||
  (hasAtom lf.1 (atomGtU64 0 1048576) && isValU8 2 lf.2) ||
  (hasAtom lf.1 (atomNotLtU64 0 5) && (hasAtom lf.1 (atomNotGtU64 0 1048576) && isValU8 0 lf.2))

private theorem body1_paths_ok :
    checkPaths Captured.body_1 24 [.scalar (.var 0 .i64 false)] predBody1 = true := rfl

private theorem law2_mux_frame_len (raw : Nat) (hRaw : raw < Spec.U64_MOD) :
    (raw < 5 →
      Spec.returnsTotal (entryProgForBody Captured.program 1) [Spec.u64Val raw] (Spec.retU8 1)) ∧
    ((5 ≤ raw ∧ raw ≤ 1048576) →
      Spec.returnsTotal (entryProgForBody Captured.program 1) [Spec.u64Val raw] (Spec.retU8 0)) ∧
    (1048576 < raw →
      Spec.returnsTotal (entryProgForBody Captured.program 1) [Spec.u64Val raw] (Spec.retU8 2)) := by
  let env := env1 (Spec.u64Val raw)
  have hEnv0 : env 0 = Spec.u64Val raw := rfl
  have hArgs : ([.scalar (.var 0 .i64 false)] : List SymVal).map (SymVal.eval env) =
      [Spec.u64Val raw] := by
    dsimp only [List.map, SymVal.eval]
    rw [eval_var_u64 hRaw hEnv0]; rfl
  let ⟨lf, hPred, hEv, hExec⟩ := runPaths_check_sound body1_paths_ok env
  rw [hArgs] at hExec
  have hValid := valid_u64_1 Captured.body_1 rfl hRaw
  have hRet := returnsTotal_of_executes (p := Captured.program) (defId := 1) rfl rfl hValid hExec
  unfold predBody1 at hPred
  cases hC1 : (hasAtom lf.1 (atomLtU64 0 5) && isValU8 1 lf.2) with
  | true =>
    have hLt := hasAtom_ltU64 hRaw (by decide) hEnv0 (Anneal.InitLemmas.bool_and_left hC1) hEv
    have hV := isValU8_eval (by decide) (Anneal.InitLemmas.bool_and_right hC1) env
    rw [hV] at hRet
    refine ⟨fun _ => hRet,
            fun hMid => False.elim (Nat.not_lt_of_ge hMid.1 hLt),
            fun hHi => False.elim (Nat.not_lt_of_ge (Nat.le_of_lt (Nat.lt_trans (by decide) hHi)) hLt)⟩
  | false =>
    rw [hC1, bool_false_or] at hPred
    cases hC2 : (hasAtom lf.1 (atomGtU64 0 1048576) && isValU8 2 lf.2) with
    | true =>
      have hGt := hasAtom_gtU64 hRaw (by decide) hEnv0 (Anneal.InitLemmas.bool_and_left hC2) hEv
      have hV := isValU8_eval (by decide) (Anneal.InitLemmas.bool_and_right hC2) env
      rw [hV] at hRet
      refine ⟨fun hLo => False.elim (Nat.not_lt_of_ge (Nat.le_of_lt (Nat.lt_trans hLo (by decide))) hGt),
              fun hMid => False.elim (Nat.not_lt_of_ge hMid.2 hGt),
              fun _ => hRet⟩
    | false =>
      rw [hC2, bool_false_or] at hPred
      have hGe5 := hasAtom_notLtU64 hRaw (by decide) hEnv0 (Anneal.InitLemmas.bool_and_left hPred) hEv
      have hR1 := Anneal.InitLemmas.bool_and_right hPred
      have hLeMax := hasAtom_notGtU64 hRaw (by decide) hEnv0 (Anneal.InitLemmas.bool_and_left hR1) hEv
      have hV := isValU8_eval (by decide) (Anneal.InitLemmas.bool_and_right hR1) env
      rw [hV] at hRet
      refine ⟨fun hLo => False.elim (Nat.not_lt_of_ge hGe5 hLo),
              fun _ => hRet,
              fun hHi => False.elim (Nat.not_lt_of_ge hLeMax hHi)⟩

/-! ## Body 2 (`mux_payload_len`) — Law 3 -/

private noncomputable def predBody2 (lf : SymBool × SymVal) : Bool :=
  (hasAtom lf.1 (atomLtU64 0 5) && isValU64 0 lf.2) ||
  (hasAtom lf.1 (atomGtU64 0 1048576) && isValU64 0 lf.2) ||
  (hasAtom lf.1 (atomNotLtU64 0 5) && (hasAtom lf.1 (atomNotGtU64 0 1048576) && isValSubU64 0 5 lf.2))

private theorem body2_paths_ok :
    checkPaths Captured.body_2 28 [.scalar (.var 0 .i64 false)] predBody2 = true := rfl

private theorem law3_mux_payload_len (raw : Nat) (hRaw : raw < Spec.U64_MOD) :
    ((5 ≤ raw ∧ raw ≤ 1048576) →
      Spec.returnsTotalPred (entryProgForBody Captured.program 2) [Spec.u64Val raw]
        (fun out => ∃ p : Nat, out = Spec.retU64 p ∧ p + 5 = raw ∧ p ≤ 1048571)) ∧
    ((raw < 5 ∨ 1048576 < raw) →
      Spec.returnsTotal (entryProgForBody Captured.program 2) [Spec.u64Val raw] (Spec.retU64 0)) := by
  let env := env1 (Spec.u64Val raw)
  have hEnv0 : env 0 = Spec.u64Val raw := rfl
  have hArgs : ([.scalar (.var 0 .i64 false)] : List SymVal).map (SymVal.eval env) =
      [Spec.u64Val raw] := by
    dsimp only [List.map, SymVal.eval]
    rw [eval_var_u64 hRaw hEnv0]; rfl
  let ⟨lf, hPred, hEv, hExec⟩ := runPaths_check_sound body2_paths_ok env
  rw [hArgs] at hExec
  have hValid := valid_u64_1 Captured.body_2 rfl hRaw
  have hRet := returnsTotal_of_executes (p := Captured.program) (defId := 2) rfl rfl hValid hExec
  unfold predBody2 at hPred
  cases hC1 : (hasAtom lf.1 (atomLtU64 0 5) && isValU64 0 lf.2) with
  | true =>
    have hLt := hasAtom_ltU64 hRaw (by decide) hEnv0 (Anneal.InitLemmas.bool_and_left hC1) hEv
    have hV := isValU64_eval (by decide) (Anneal.InitLemmas.bool_and_right hC1) env
    rw [hV] at hRet
    exact ⟨fun hMid => False.elim (Nat.not_lt_of_ge hMid.1 hLt), fun _ => hRet⟩
  | false =>
    rw [hC1, bool_false_or] at hPred
    cases hC2 : (hasAtom lf.1 (atomGtU64 0 1048576) && isValU64 0 lf.2) with
    | true =>
      have hGt := hasAtom_gtU64 hRaw (by decide) hEnv0 (Anneal.InitLemmas.bool_and_left hC2) hEv
      have hV := isValU64_eval (by decide) (Anneal.InitLemmas.bool_and_right hC2) env
      rw [hV] at hRet
      exact ⟨fun hMid => False.elim (Nat.not_lt_of_ge hMid.2 hGt), fun _ => hRet⟩
    | false =>
      rw [hC2, bool_false_or] at hPred
      have hGe5 := hasAtom_notLtU64 hRaw (by decide) hEnv0 (Anneal.InitLemmas.bool_and_left hPred) hEv
      have hR1 := Anneal.InitLemmas.bool_and_right hPred
      have hLeMax := hasAtom_notGtU64 hRaw (by decide) hEnv0 (Anneal.InitLemmas.bool_and_left hR1) hEv
      have hV := isValSubU64_eval hRaw hGe5 hEnv0 (Anneal.InitLemmas.bool_and_right hR1)
      rw [hV] at hRet
      refine ⟨fun _ => returnsTotalPred_of_returnsTotal hRet ⟨raw - 5, rfl, ?_, ?_⟩, fun hOut => ?_⟩
      · exact Anneal.InitLemmas.nat_sub_add_cancel hGe5
      · apply Anneal.InitLemmas.nat_le_of_add_le_add_right (c := 5)
        rw [Anneal.InitLemmas.nat_sub_add_cancel hGe5]
        exact hLeMax
      · cases hOut with
        | inl hLo => exact False.elim (Nat.not_lt_of_ge hGe5 hLo)
        | inr hHi => exact False.elim (Nat.not_lt_of_ge hLeMax hHi)

/-! ## Body 3 (`classify_batch_inner`) — Law 4 -/

private noncomputable def predBody3 (lf : SymBool × SymVal) : Bool :=
  (hasAtom lf.1 (atomLtU64 1 5) && isValU8 1 lf.2) ||
  (hasAtom lf.1 (atomGtU64 1 1048576) && isValU8 1 lf.2) ||
  (hasAtom lf.1 (atomNotLtU64 1 5) && (hasAtom lf.1 (atomNotGtU64 1 1048576) &&
    (hasAtom lf.1 (atomEqU8 0 8) && isValU8 2 lf.2))) ||
  (hasAtom lf.1 (atomNotLtU64 1 5) && (hasAtom lf.1 (atomNotGtU64 1 1048576) &&
    (hasAtom lf.1 (atomNotEqU8 0 8) && isValU8 0 lf.2)))

private theorem body3_paths_ok :
    checkPaths Captured.body_3 34
      [.scalar (.var 0 .i8 false), .scalar (.var 1 .i64 false)] predBody3 = true := rfl

private theorem law4_batch_inner (ty len : Nat) (hTy : ty < 256) (hLen : len < Spec.U64_MOD) :
    ((len < 5 ∨ 1048576 < len) →
      Spec.returnsTotal (entryProgForBody Captured.program 3)
        [Spec.u8Val ty, Spec.u64Val len] (Spec.retU8 1)) ∧
    ((5 ≤ len ∧ len ≤ 1048576 ∧ ty = 8) →
      Spec.returnsTotal (entryProgForBody Captured.program 3)
        [Spec.u8Val ty, Spec.u64Val len] (Spec.retU8 2)) ∧
    ((5 ≤ len ∧ len ≤ 1048576 ∧ ty ≠ 8) →
      Spec.returnsTotal (entryProgForBody Captured.program 3)
        [Spec.u8Val ty, Spec.u64Val len] (Spec.retU8 0)) := by
  let env := env2 (Spec.u8Val ty) (Spec.u64Val len)
  have hEnv0 : env 0 = Spec.u8Val ty := rfl
  have hEnv1 : env 1 = Spec.u64Val len := rfl
  have hArgs : ([.scalar (.var 0 .i8 false), .scalar (.var 1 .i64 false)] : List SymVal).map
      (SymVal.eval env) = [Spec.u8Val ty, Spec.u64Val len] := by
    dsimp only [List.map, SymVal.eval]
    rw [eval_var_u8 hTy hEnv0, eval_var_u64 hLen hEnv1]; rfl
  let ⟨lf, hPred, hEv, hExec⟩ := runPaths_check_sound body3_paths_ok env
  rw [hArgs] at hExec
  have hValid := valid_u8_u64 Captured.body_3 rfl hTy hLen
  have hRet := returnsTotal_of_executes (p := Captured.program) (defId := 3) rfl rfl hValid hExec
  unfold predBody3 at hPred
  cases hC1 : (hasAtom lf.1 (atomLtU64 1 5) && isValU8 1 lf.2) with
  | true =>
    have hLt := hasAtom_ltU64 hLen (by decide) hEnv1 (Anneal.InitLemmas.bool_and_left hC1) hEv
    have hV := isValU8_eval (by decide) (Anneal.InitLemmas.bool_and_right hC1) env
    rw [hV] at hRet
    exact ⟨fun _ => hRet,
           fun h => False.elim (Nat.not_lt_of_ge h.1 hLt),
           fun h => False.elim (Nat.not_lt_of_ge h.1 hLt)⟩
  | false =>
    rw [hC1, bool_false_or] at hPred
    cases hC2 : (hasAtom lf.1 (atomGtU64 1 1048576) && isValU8 1 lf.2) with
    | true =>
      have hGt := hasAtom_gtU64 hLen (by decide) hEnv1 (Anneal.InitLemmas.bool_and_left hC2) hEv
      have hV := isValU8_eval (by decide) (Anneal.InitLemmas.bool_and_right hC2) env
      rw [hV] at hRet
      exact ⟨fun _ => hRet,
             fun h => False.elim (Nat.not_lt_of_ge h.2.1 hGt),
             fun h => False.elim (Nat.not_lt_of_ge h.2.1 hGt)⟩
    | false =>
      rw [hC2, bool_false_or] at hPred
      cases hC3 : (hasAtom lf.1 (atomNotLtU64 1 5) && (hasAtom lf.1 (atomNotGtU64 1 1048576) &&
          (hasAtom lf.1 (atomEqU8 0 8) && isValU8 2 lf.2))) with
      | true =>
        have hGe5 := hasAtom_notLtU64 hLen (by decide) hEnv1 (Anneal.InitLemmas.bool_and_left hC3) hEv
        have hR1 := Anneal.InitLemmas.bool_and_right hC3
        have hLeMax := hasAtom_notGtU64 hLen (by decide) hEnv1 (Anneal.InitLemmas.bool_and_left hR1) hEv
        have hR2 := Anneal.InitLemmas.bool_and_right hR1
        have hEq8 := hasAtom_eqU8 hTy (by decide) hEnv0 (Anneal.InitLemmas.bool_and_left hR2) hEv
        have hV := isValU8_eval (by decide) (Anneal.InitLemmas.bool_and_right hR2) env
        rw [hV] at hRet
        refine ⟨fun hOut => ?_, fun _ => hRet, fun hNe => False.elim (hNe.2.2 hEq8)⟩
        cases hOut with
        | inl hLo => exact False.elim (Nat.not_lt_of_ge hGe5 hLo)
        | inr hHi => exact False.elim (Nat.not_lt_of_ge hLeMax hHi)
      | false =>
        rw [hC3, bool_false_or] at hPred
        have hGe5 := hasAtom_notLtU64 hLen (by decide) hEnv1 (Anneal.InitLemmas.bool_and_left hPred) hEv
        have hR1 := Anneal.InitLemmas.bool_and_right hPred
        have hLeMax := hasAtom_notGtU64 hLen (by decide) hEnv1 (Anneal.InitLemmas.bool_and_left hR1) hEv
        have hR2 := Anneal.InitLemmas.bool_and_right hR1
        have hNe8 := hasAtom_notEqU8 hTy (by decide) hEnv0 (Anneal.InitLemmas.bool_and_left hR2) hEv
        have hV := isValU8_eval (by decide) (Anneal.InitLemmas.bool_and_right hR2) env
        rw [hV] at hRet
        refine ⟨fun hOut => ?_, fun hEq => False.elim (hNe8 hEq.2.2), fun _ => hRet⟩
        cases hOut with
        | inl hLo => exact False.elim (Nat.not_lt_of_ge hGe5 hLo)
        | inr hHi => exact False.elim (Nat.not_lt_of_ge hLeMax hHi)

/-! ## Body 4 (`sealed_tunnel_frame_len`) — Law 5 -/

private noncomputable def predBody4 (lf : SymBool × SymVal) : Bool :=
  (hasAtom lf.1 (atomLeU64 0 1048507) && isValAddU64 0 22 lf.2) ||
  (hasAtom lf.1 (atomNotLeU64 0 1048507) && isValU64 0 lf.2)

private theorem body4_paths_ok :
    checkPaths Captured.body_4 20 [.scalar (.var 0 .i64 false)] predBody4 = true := rfl

private theorem law5_sealed_tunnel_len (plain : Nat) (hPlain : plain < Spec.U64_MOD) :
    (plain ≤ 1048507 →
      Spec.returnsTotalPred (entryProgForBody Captured.program 4) [Spec.u64Val plain]
        (fun out => ∃ w : Nat, out = Spec.retU64 w ∧ w = plain + 22 ∧ 22 ≤ w ∧ w ≤ 1048576)) ∧
    (1048507 < plain →
      Spec.returnsTotal (entryProgForBody Captured.program 4) [Spec.u64Val plain] (Spec.retU64 0)) := by
  let env := env1 (Spec.u64Val plain)
  have hEnv0 : env 0 = Spec.u64Val plain := rfl
  have hArgs : ([.scalar (.var 0 .i64 false)] : List SymVal).map (SymVal.eval env) =
      [Spec.u64Val plain] := by
    dsimp only [List.map, SymVal.eval]
    rw [eval_var_u64 hPlain hEnv0]; rfl
  let ⟨lf, hPred, hEv, hExec⟩ := runPaths_check_sound body4_paths_ok env
  rw [hArgs] at hExec
  have hValid := valid_u64_1 Captured.body_4 rfl hPlain
  have hRet := returnsTotal_of_executes (p := Captured.program) (defId := 4) rfl rfl hValid hExec
  unfold predBody4 at hPred
  cases hC1 : (hasAtom lf.1 (atomLeU64 0 1048507) && isValAddU64 0 22 lf.2) with
  | true =>
    have hLe := hasAtom_leU64 hPlain (by decide) hEnv0 (Anneal.InitLemmas.bool_and_left hC1) hEv
    have hSumMax : plain + 22 ≤ 1048576 :=
      Nat.le_trans (Nat.add_le_add_right hLe 22) (by decide)
    have hSumMod : plain + 22 < Spec.U64_MOD := Nat.lt_of_le_of_lt hSumMax (by decide)
    have hV := isValAddU64_eval hPlain (by decide) hSumMod hEnv0 (Anneal.InitLemmas.bool_and_right hC1)
    rw [hV] at hRet
    refine ⟨fun _ => returnsTotalPred_of_returnsTotal hRet
              ⟨plain + 22, rfl, rfl, Nat.le_add_left 22 plain, hSumMax⟩,
            fun hGt => False.elim (Nat.not_lt_of_ge hLe hGt)⟩
  | false =>
    rw [hC1, bool_false_or] at hPred
    have hGt := hasAtom_notLeU64 hPlain (by decide) hEnv0 (Anneal.InitLemmas.bool_and_left hPred) hEv
    have hV := isValU64_eval (by decide) (Anneal.InitLemmas.bool_and_right hPred) env
    rw [hV] at hRet
    exact ⟨fun hLe => False.elim (Nat.not_lt_of_ge hLe hGt), fun _ => hRet⟩

/-! ## Body 5 (`next_aead_nonce`) — Law 6 -/

private noncomputable def predBody5 (lf : SymBool × SymVal) : Bool :=
  (hasAtom lf.1 (atomLtU64 0 Spec.U64_MAX) && isValAddU64 0 1 lf.2) ||
  (hasAtom lf.1 (atomNotLtU64 0 Spec.U64_MAX) && isValU64 Spec.U64_MAX lf.2)

private theorem body5_paths_ok :
    checkPaths Captured.body_5 20 [.scalar (.var 0 .i64 false)] predBody5 = true := rfl

private theorem law6_nonce_monotonic (c : Nat) (hC : c < Spec.U64_MOD) :
    (c < Spec.U64_MAX →
      Spec.returnsTotalPred (entryProgForBody Captured.program 5) [Spec.u64Val c]
        (fun out => ∃ n : Nat, out = Spec.retU64 n ∧ n = c + 1 ∧ c < n ∧ n < Spec.U64_MOD)) ∧
    (c = Spec.U64_MAX →
      Spec.returnsTotal (entryProgForBody Captured.program 5) [Spec.u64Val c] (Spec.retU64 Spec.U64_MAX)) := by
  let env := env1 (Spec.u64Val c)
  have hEnv0 : env 0 = Spec.u64Val c := rfl
  have hArgs : ([.scalar (.var 0 .i64 false)] : List SymVal).map (SymVal.eval env) =
      [Spec.u64Val c] := by
    dsimp only [List.map, SymVal.eval]
    rw [eval_var_u64 hC hEnv0]; rfl
  let ⟨lf, hPred, hEv, hExec⟩ := runPaths_check_sound body5_paths_ok env
  rw [hArgs] at hExec
  have hValid := valid_u64_1 Captured.body_5 rfl hC
  have hRet := returnsTotal_of_executes (p := Captured.program) (defId := 5) rfl rfl hValid hExec
  unfold predBody5 at hPred
  cases hC1 : (hasAtom lf.1 (atomLtU64 0 Spec.U64_MAX) && isValAddU64 0 1 lf.2) with
  | true =>
    have hLt := hasAtom_ltU64 hC (by decide) hEnv0 (Anneal.InitLemmas.bool_and_left hC1) hEv
    have hSumMod : c + 1 < Spec.U64_MOD := by
      rw [← u64_max_succ_eq_mod]
      exact Nat.add_lt_add_right hLt 1
    have hV := isValAddU64_eval hC (by decide) hSumMod hEnv0 (Anneal.InitLemmas.bool_and_right hC1)
    rw [hV] at hRet
    refine ⟨fun _ => returnsTotalPred_of_returnsTotal hRet
              ⟨c + 1, rfl, rfl, Nat.lt_succ_self c, hSumMod⟩,
            fun hEq => (by subst hEq; exact False.elim (Nat.lt_irrefl _ hLt))⟩
  | false =>
    rw [hC1, bool_false_or] at hPred
    have hGe := hasAtom_notLtU64 hC (by decide) hEnv0 (Anneal.InitLemmas.bool_and_left hPred) hEv
    have hV := isValU64_eval (by decide) (Anneal.InitLemmas.bool_and_right hPred) env
    rw [hV] at hRet
    exact ⟨fun hLt => False.elim (Nat.not_lt_of_ge hGe hLt), fun _ => hRet⟩

/-! ## Body 6 (`is_valid_tunnel_frame`) — Branchless Straight-Line Law 7 -/

-- Match `(kind == expKind) & (len == expLen)` returned by stages 0 & 1
private noncomputable def isRetHelloExpr (expKind expLen : Nat) : SymRes → Bool
  | .ret (.bool (.bin .bitAnd
      (.cmp .eq (.var 0 .i8 false) (.lit ⟨.i8, false, kb⟩))
      (.cmp .eq (.var 1 .i64 false) (.lit ⟨.i64, false, lb⟩)))) =>
      Nat.beq kb.toNat expKind && Nat.beq lb.toNat expLen
  | _ => false

private theorem isRetHelloExpr_sound {r : SymRes} {expKind expLen kind len : Nat}
    {env : SymEnv}
    (hKind : kind < 256) (hExpK : expKind < 256)
    (hLen : len < Spec.U64_MOD) (hExpL : expLen < Spec.U64_MOD)
    (hEnv0 : env 0 = Spec.u8Val kind) (hEnv1 : env 1 = Spec.u64Val len)
    (h : isRetHelloExpr expKind expLen r = true) :
    ∃ v : SymVal, r = .ret v ∧
      v.eval env = .bool ((Int.ofNat kind == Int.ofNat expKind) && (Int.ofNat len == Int.ofNat expLen)) := by
  cases r with
  | step _ => cases h
  | stuck => cases h
  | ret v =>
    cases v with
    | bool sb =>
      cases sb with
      | bin op l r2 =>
        cases op <;> try cases h
        cases l with
        | cmp op1 l1 r1 =>
          cases op1 <;> try cases h
          cases l1 with
          | var i1 w1 s1 =>
            cases i1 <;> try cases h
            cases w1 <;> try cases h
            cases s1 <;> try cases h
            cases r1 with
            | lit sv1 =>
              cases sv1 with
              | mk rw1 rs1 kb =>
                cases rw1 <;> try cases h
                cases rs1 <;> try cases h
                cases r2 with
                | cmp op2 l2 r2b =>
                  cases op2 <;> try cases h
                  cases l2 with
                  | var i2 w2 s2 =>
                    cases i2 with
                    | zero => cases h
                    | succ i2' =>
                      cases i2' <;> try cases h
                      cases w2 <;> try cases h
                      cases s2 <;> try cases h
                      cases r2b with
                      | lit sv2 =>
                        cases sv2 with
                        | mk rw2 rs2 lb =>
                          cases rw2 <;> try cases h
                          cases rs2 <;> try cases h
                          dsimp only [isRetHelloExpr] at h
                          have hk := Nat.eq_of_beq_eq_true (Anneal.InitLemmas.bool_and_left h)
                          have hl := Nat.eq_of_beq_eq_true (Anneal.InitLemmas.bool_and_right h)
                          refine ⟨_, rfl, ?_⟩
                          change Val.bool
                            (match evalBinOpComp .bitAnd
                                (.bool ((SymBool.cmp .eq (.var 0 .i8 false) (.lit ⟨.i8, false, kb⟩)).eval env))
                                (.bool ((SymBool.cmp .eq (.var 1 .i64 false) (.lit ⟨.i64, false, lb⟩)).eval env)) with
                              | .ok (.bool b) => b
                              | _ => false) = _
                          rw [eval_cmp_u8_eq hKind hExpK hEnv0 hk,
                              eval_cmp_u64_eq hLen hExpL hEnv1 hl,
                              evalBinOpComp_eq]
                          rfl
                      | _ => cases h
                  | _ => cases h
                | _ => cases h
            | _ => cases h
          | _ => cases h
        | _ => cases h
      | _ => cases h
    | _ => cases h

-- Match `((kind == expKind) & (len >= 17)) & (len <= 1048571)` returned by stages 2 & 3
private noncomputable def isRetEncExpr (expKind : Nat) : SymRes → Bool
  | .ret (.bool (.bin .bitAnd
      (.bin .bitAnd
        (.cmp .eq (.var 0 .i8 false) (.lit ⟨.i8, false, kb⟩))
        (.cmp .ge (.var 1 .i64 false) (.lit ⟨.i64, false, lo⟩)))
      (.cmp .le (.var 1 .i64 false) (.lit ⟨.i64, false, hi⟩)))) =>
      Nat.beq kb.toNat expKind && (Nat.beq lo.toNat 17 && Nat.beq hi.toNat 1048571)
  | _ => false

private theorem isRetEncExpr_sound {r : SymRes} {expKind kind len : Nat}
    {env : SymEnv}
    (hKind : kind < 256) (hExpK : expKind < 256)
    (hLen : len < Spec.U64_MOD)
    (hEnv0 : env 0 = Spec.u8Val kind) (hEnv1 : env 1 = Spec.u64Val len)
    (h : isRetEncExpr expKind r = true) :
    ∃ v : SymVal, r = .ret v ∧
      v.eval env = .bool (((Int.ofNat kind == Int.ofNat expKind) && decide (17 ≤ len)) &&
        decide (len ≤ 1048571)) := by
  cases r with
  | step _ => cases h
  | stuck => cases h
  | ret v =>
    cases v with
    | bool sb =>
      cases sb with
      | bin opOut lOut rOut =>
        cases opOut <;> try cases h
        cases lOut with
        | bin opIn lIn rIn =>
          cases opIn <;> try cases h
          cases lIn with
          | cmp op1 l1 r1 =>
            cases op1 <;> try cases h
            cases l1 with
            | var i1 w1 s1 =>
              cases i1 <;> try cases h
              cases w1 <;> try cases h
              cases s1 <;> try cases h
              cases r1 with
              | lit sv1 =>
                cases sv1 with
                | mk rw1 rs1 kb =>
                  cases rw1 <;> try cases h
                  cases rs1 <;> try cases h
                  cases rIn with
                  | cmp op2 l2 r2 =>
                    cases op2 <;> try cases h
                    cases l2 with
                    | var i2 w2 s2 =>
                      cases i2 with
                      | zero => cases h
                      | succ i2' =>
                        cases i2' <;> try cases h
                        cases w2 <;> try cases h
                        cases s2 <;> try cases h
                        cases r2 with
                        | lit sv2 =>
                          cases sv2 with
                          | mk rw2 rs2 lo =>
                            cases rw2 <;> try cases h
                            cases rs2 <;> try cases h
                            cases rOut with
                            | cmp op3 l3 r3 =>
                              cases op3 <;> try cases h
                              cases l3 with
                              | var i3 w3 s3 =>
                                cases i3 with
                                | zero => cases h
                                | succ i3' =>
                                  cases i3' <;> try cases h
                                  cases w3 <;> try cases h
                                  cases s3 <;> try cases h
                                  cases r3 with
                                  | lit sv3 =>
                                    cases sv3 with
                                    | mk rw3 rs3 hi =>
                                      cases rw3 <;> try cases h
                                      cases rs3 <;> try cases h
                                      dsimp only [isRetEncExpr] at h
                                      have hk := Nat.eq_of_beq_eq_true (Anneal.InitLemmas.bool_and_left h)
                                      have hR := Anneal.InitLemmas.bool_and_right h
                                      have hlo := Nat.eq_of_beq_eq_true (Anneal.InitLemmas.bool_and_left hR)
                                      have hhi := Nat.eq_of_beq_eq_true (Anneal.InitLemmas.bool_and_right hR)
                                      refine ⟨_, rfl, ?_⟩
                                      change Val.bool
                                        (match evalBinOpComp .bitAnd
                                            (.bool (match evalBinOpComp .bitAnd
                                              (.bool ((SymBool.cmp .eq (.var 0 .i8 false) (.lit ⟨.i8, false, kb⟩)).eval env))
                                              (.bool ((SymBool.cmp .ge (.var 1 .i64 false) (.lit ⟨.i64, false, lo⟩)).eval env)) with
                                              | .ok (.bool b) => b
                                              | _ => false))
                                            (.bool ((SymBool.cmp .le (.var 1 .i64 false) (.lit ⟨.i64, false, hi⟩)).eval env)) with
                                          | .ok (.bool b) => b
                                          | _ => false) = _
                                      rw [eval_cmp_u8_eq hKind hExpK hEnv0 hk,
                                          eval_cmp_u64_ge hLen (by decide) hEnv1 hlo,
                                          eval_cmp_u64_le hLen (by decide) hEnv1 hhi,
                                          evalBinOpComp_eq, evalBinOpComp_eq]
                                      rfl
                                  | _ => cases h
                              | _ => cases h
                            | _ => cases h
                        | _ => cases h
                    | _ => cases h
                  | _ => cases h
              | _ => cases h
            | _ => cases h
          | _ => cases h
        | _ => cases h
      | _ => cases h
    | _ => cases h

-- Just 4 instant single-path `rfl`s for stages 0..3 + 4 fast chunks for `stage >= 4`!
private theorem b6_s0_run :
    isRetHelloExpr 17 33
      (symRunSteps Captured.body_6 24
        (symEntry Captured.body_6
          [.conc (Spec.u8Val 0), .scalar (.var 0 .i8 false), .scalar (.var 1 .i64 false)])) = true := rfl

private theorem b6_s1_run :
    isRetHelloExpr 18 97
      (symRunSteps Captured.body_6 24
        (symEntry Captured.body_6
          [.conc (Spec.u8Val 1), .scalar (.var 0 .i8 false), .scalar (.var 1 .i64 false)])) = true := rfl

private theorem b6_s2_run :
    isRetEncExpr 19
      (symRunSteps Captured.body_6 32
        (symEntry Captured.body_6
          [.conc (Spec.u8Val 2), .scalar (.var 0 .i8 false), .scalar (.var 1 .i64 false)])) = true := rfl

private theorem b6_s3_run :
    isRetEncExpr 20
      (symRunSteps Captured.body_6 32
        (symEntry Captured.body_6
          [.conc (Spec.u8Val 3), .scalar (.var 0 .i8 false), .scalar (.var 1 .i64 false)])) = true := rfl

private noncomputable def checkB6StageGe4 (s : Nat) : Bool :=
  if Nat.blt s 4 then true
  else isRetBoolRes
    (symRunSteps Captured.body_6 16
      (symEntry Captured.body_6
        [.conc (Spec.u8Val s), .scalar (.var 0 .i8 false), .scalar (.var 1 .i64 false)]))
    false

private theorem b6_ge4_0 : natAllFrom 0 64 checkB6StageGe4 = true := rfl
private theorem b6_ge4_1 : natAllFrom 64 64 checkB6StageGe4 = true := rfl
private theorem b6_ge4_2 : natAllFrom 128 64 checkB6StageGe4 = true := rfl
private theorem b6_ge4_3 : natAllFrom 192 64 checkB6StageGe4 = true := rfl

private theorem b6_hello_stage {stage expKind expLen kind len : Nat}
    (hStage : stage < 256) (hKind : kind < 256) (hExpK : expKind < 256)
    (hLen : len < Spec.U64_MOD) (hExpL : expLen < Spec.U64_MOD)
    (hRun : isRetHelloExpr expKind expLen
      (symRunSteps Captured.body_6 24
        (symEntry Captured.body_6
          [.conc (Spec.u8Val stage), .scalar (.var 0 .i8 false), .scalar (.var 1 .i64 false)])) = true) :
    Spec.returnsTotal (entryProgForBody Captured.program 6)
      [Spec.u8Val stage, Spec.u8Val kind, Spec.u64Val len]
      (Spec.retBool ((Int.ofNat kind == Int.ofNat expKind) && (Int.ofNat len == Int.ofNat expLen))) := by
  let env := env2 (Spec.u8Val kind) (Spec.u64Val len)
  have hEnv0 : env 0 = Spec.u8Val kind := rfl
  have hEnv1 : env 1 = Spec.u64Val len := rfl
  let ⟨v, hStep, hEval⟩ := isRetHelloExpr_sound hKind hExpK hLen hExpL hEnv0 hEnv1 hRun
  have hArgs : ([.conc (Spec.u8Val stage), .scalar (.var 0 .i8 false),
      .scalar (.var 1 .i64 false)] : List SymVal).map (SymVal.eval env) =
      [Spec.u8Val stage, Spec.u8Val kind, Spec.u64Val len] := by
    dsimp only [List.map, SymVal.eval]
    rw [eval_var_u8 hKind hEnv0, eval_var_u64 hLen hEnv1]; rfl
  have hValid : ValidEntryArgs Captured.body_6
      (([.conc (Spec.u8Val stage), .scalar (.var 0 .i8 false),
        .scalar (.var 1 .i64 false)] : List SymVal).map (SymVal.eval env)) := by
    rw [hArgs]
    exact valid_u8_u8_u64 Captured.body_6 rfl hStage hKind hLen
  have hB := symRunSteps_entry_behavior (p := Captured.program) (defId := 6)
    (args := [.conc (Spec.u8Val stage), .scalar (.var 0 .i8 false), .scalar (.var 1 .i64 false)])
    rfl rfl env hValid hStep
  rw [hArgs, hEval] at hB
  exact ⟨hB.2.2.2.2, hB.2.2.2.1, hB.2.2.1⟩

private theorem b6_enc_stage {stage expKind kind len : Nat}
    (hStage : stage < 256) (hKind : kind < 256) (hExpK : expKind < 256)
    (hLen : len < Spec.U64_MOD)
    (hRun : isRetEncExpr expKind
      (symRunSteps Captured.body_6 32
        (symEntry Captured.body_6
          [.conc (Spec.u8Val stage), .scalar (.var 0 .i8 false), .scalar (.var 1 .i64 false)])) = true) :
    Spec.returnsTotal (entryProgForBody Captured.program 6)
      [Spec.u8Val stage, Spec.u8Val kind, Spec.u64Val len]
      (Spec.retBool (((Int.ofNat kind == Int.ofNat expKind) && decide (17 ≤ len)) &&
        decide (len ≤ 1048571))) := by
  let env := env2 (Spec.u8Val kind) (Spec.u64Val len)
  have hEnv0 : env 0 = Spec.u8Val kind := rfl
  have hEnv1 : env 1 = Spec.u64Val len := rfl
  let ⟨v, hStep, hEval⟩ := isRetEncExpr_sound hKind hExpK hLen hEnv0 hEnv1 hRun
  have hArgs : ([.conc (Spec.u8Val stage), .scalar (.var 0 .i8 false),
      .scalar (.var 1 .i64 false)] : List SymVal).map (SymVal.eval env) =
      [Spec.u8Val stage, Spec.u8Val kind, Spec.u64Val len] := by
    dsimp only [List.map, SymVal.eval]
    rw [eval_var_u8 hKind hEnv0, eval_var_u64 hLen hEnv1]; rfl
  have hValid : ValidEntryArgs Captured.body_6
      (([.conc (Spec.u8Val stage), .scalar (.var 0 .i8 false),
        .scalar (.var 1 .i64 false)] : List SymVal).map (SymVal.eval env)) := by
    rw [hArgs]
    exact valid_u8_u8_u64 Captured.body_6 rfl hStage hKind hLen
  have hB := symRunSteps_entry_behavior (p := Captured.program) (defId := 6)
    (args := [.conc (Spec.u8Val stage), .scalar (.var 0 .i8 false), .scalar (.var 1 .i64 false)])
    rfl rfl env hValid hStep
  rw [hArgs, hEval] at hB
  exact ⟨hB.2.2.2.2, hB.2.2.2.1, hB.2.2.1⟩

private theorem b6_stageGe4_false {stage kind len : Nat}
    (hStage : stage < 256) (hKind : kind < 256) (hLen : len < Spec.U64_MOD)
    (hGe4 : 4 ≤ stage) :
    Spec.returnsTotal (entryProgForBody Captured.program 6)
      [Spec.u8Val stage, Spec.u8Val kind, Spec.u64Val len] (Spec.retBool false) := by
  have hChk := checkAll4 checkB6StageGe4 b6_ge4_0 b6_ge4_1 b6_ge4_2 b6_ge4_3 hStage
  have hNotLt : Nat.blt stage 4 = false :=
    (Anneal.InitLemmas.nat_blt_false_iff stage 4).mpr hGe4
  unfold checkB6StageGe4 at hChk
  rw [hNotLt] at hChk
  change isRetBoolRes (symRunSteps Captured.body_6 16
    (symEntry Captured.body_6
      [.conc (Spec.u8Val stage), .scalar (.var 0 .i8 false), .scalar (.var 1 .i64 false)])) false = true at hChk
  have hRun := isRetBoolRes_sound hChk
  let env := env2 (Spec.u8Val kind) (Spec.u64Val len)
  have hEnv0 : env 0 = Spec.u8Val kind := rfl
  have hEnv1 : env 1 = Spec.u64Val len := rfl
  have hArgs : ([.conc (Spec.u8Val stage), .scalar (.var 0 .i8 false),
      .scalar (.var 1 .i64 false)] : List SymVal).map (SymVal.eval env) =
      [Spec.u8Val stage, Spec.u8Val kind, Spec.u64Val len] := by
    dsimp only [List.map, SymVal.eval]
    rw [eval_var_u8 hKind hEnv0, eval_var_u64 hLen hEnv1]; rfl
  have hValid : ValidEntryArgs Captured.body_6
      (([.conc (Spec.u8Val stage), .scalar (.var 0 .i8 false),
        .scalar (.var 1 .i64 false)] : List SymVal).map (SymVal.eval env)) := by
    rw [hArgs]
    exact valid_u8_u8_u64 Captured.body_6 rfl hStage hKind hLen
  have hB := symRunSteps_entry_behavior (p := Captured.program) (defId := 6)
    (args := [.conc (Spec.u8Val stage), .scalar (.var 0 .i8 false), .scalar (.var 1 .i64 false)])
    rfl rfl env hValid hRun
  rw [hArgs] at hB
  exact ⟨hB.2.2.2.2, hB.2.2.2.1, hB.2.2.1⟩

private theorem law7_tunnel_frame (stage kind len : Nat)
    (hStage : stage < 256) (hKind : kind < 256) (hLen : len < Spec.U64_MOD) :
    ((stage = 0 ∧ kind = 17 ∧ len = 33) →
      Spec.returnsTotal (entryProgForBody Captured.program 6)
        [Spec.u8Val stage, Spec.u8Val kind, Spec.u64Val len] (Spec.retBool true)) ∧
    ((stage = 0 ∧ (kind ≠ 17 ∨ len ≠ 33)) →
      Spec.returnsTotal (entryProgForBody Captured.program 6)
        [Spec.u8Val stage, Spec.u8Val kind, Spec.u64Val len] (Spec.retBool false)) ∧
    ((stage = 1 ∧ kind = 18 ∧ len = 97) →
      Spec.returnsTotal (entryProgForBody Captured.program 6)
        [Spec.u8Val stage, Spec.u8Val kind, Spec.u64Val len] (Spec.retBool true)) ∧
    ((stage = 1 ∧ (kind ≠ 18 ∨ len ≠ 97)) →
      Spec.returnsTotal (entryProgForBody Captured.program 6)
        [Spec.u8Val stage, Spec.u8Val kind, Spec.u64Val len] (Spec.retBool false)) ∧
    ((stage = 2 ∧ kind = 19 ∧ 17 ≤ len ∧ len ≤ 1048571) →
      Spec.returnsTotal (entryProgForBody Captured.program 6)
        [Spec.u8Val stage, Spec.u8Val kind, Spec.u64Val len] (Spec.retBool true)) ∧
    ((stage = 2 ∧ (kind ≠ 19 ∨ len < 17 ∨ 1048571 < len)) →
      Spec.returnsTotal (entryProgForBody Captured.program 6)
        [Spec.u8Val stage, Spec.u8Val kind, Spec.u64Val len] (Spec.retBool false)) ∧
    ((stage = 3 ∧ kind = 20 ∧ 17 ≤ len ∧ len ≤ 1048571) →
      Spec.returnsTotal (entryProgForBody Captured.program 6)
        [Spec.u8Val stage, Spec.u8Val kind, Spec.u64Val len] (Spec.retBool true)) ∧
    ((stage = 3 ∧ (kind ≠ 20 ∨ len < 17 ∨ 1048571 < len)) →
      Spec.returnsTotal (entryProgForBody Captured.program 6)
        [Spec.u8Val stage, Spec.u8Val kind, Spec.u64Val len] (Spec.retBool false)) ∧
    (4 ≤ stage →
      Spec.returnsTotal (entryProgForBody Captured.program 6)
        [Spec.u8Val stage, Spec.u8Val kind, Spec.u64Val len] (Spec.retBool false)) := by
  refine ⟨?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, fun hGe4 => b6_stageGe4_false hStage hKind hLen hGe4⟩
  · intro ⟨hS, hK, hL⟩
    subst hS
    have hE := b6_hello_stage (by decide) hKind (by decide) hLen (by decide) b6_s0_run
    rw [(int_ofNat_beq_true_iff kind 17).mpr hK, (int_ofNat_beq_true_iff len 33).mpr hL] at hE
    exact hE
  · intro ⟨hS, hBad⟩
    subst hS
    have hE := b6_hello_stage (by decide) hKind (by decide) hLen (by decide) b6_s0_run
    cases hBad with
    | inl hNk =>
      rw [(int_ofNat_beq_false_iff kind 17).mpr hNk, Anneal.InitLemmas.bool_and_false_left] at hE
      exact hE
    | inr hNl =>
      rw [(int_ofNat_beq_false_iff len 33).mpr hNl, Anneal.InitLemmas.bool_and_false_right] at hE
      exact hE
  · intro ⟨hS, hK, hL⟩
    subst hS
    have hE := b6_hello_stage (by decide) hKind (by decide) hLen (by decide) b6_s1_run
    rw [(int_ofNat_beq_true_iff kind 18).mpr hK, (int_ofNat_beq_true_iff len 97).mpr hL] at hE
    exact hE
  · intro ⟨hS, hBad⟩
    subst hS
    have hE := b6_hello_stage (by decide) hKind (by decide) hLen (by decide) b6_s1_run
    cases hBad with
    | inl hNk =>
      rw [(int_ofNat_beq_false_iff kind 18).mpr hNk, Anneal.InitLemmas.bool_and_false_left] at hE
      exact hE
    | inr hNl =>
      rw [(int_ofNat_beq_false_iff len 97).mpr hNl, Anneal.InitLemmas.bool_and_false_right] at hE
      exact hE
  · intro ⟨hS, hK, hLo, hHi⟩
    subst hS
    have hE := b6_enc_stage (by decide) hKind (by decide) hLen b6_s2_run
    rw [(int_ofNat_beq_true_iff kind 19).mpr hK, decide_eq_true hLo, decide_eq_true hHi] at hE
    exact hE
  · intro ⟨hS, hBad⟩
    subst hS
    have hE := b6_enc_stage (by decide) hKind (by decide) hLen b6_s2_run
    cases hBad with
    | inl hNk =>
      rw [(int_ofNat_beq_false_iff kind 19).mpr hNk,
          Anneal.InitLemmas.bool_and_false_left, Anneal.InitLemmas.bool_and_false_left] at hE
      exact hE
    | inr hRng =>
      cases hRng with
      | inl hLo =>
        rw [decide_eq_false (Nat.not_le_of_gt hLo),
            Anneal.InitLemmas.bool_and_false_right, Anneal.InitLemmas.bool_and_false_left] at hE
        exact hE
      | inr hHi =>
        rw [decide_eq_false (Nat.not_le_of_gt hHi), Anneal.InitLemmas.bool_and_false_right] at hE
        exact hE
  · intro ⟨hS, hK, hLo, hHi⟩
    subst hS
    have hE := b6_enc_stage (by decide) hKind (by decide) hLen b6_s3_run
    rw [(int_ofNat_beq_true_iff kind 20).mpr hK, decide_eq_true hLo, decide_eq_true hHi] at hE
    exact hE
  · intro ⟨hS, hBad⟩
    subst hS
    have hE := b6_enc_stage (by decide) hKind (by decide) hLen b6_s3_run
    cases hBad with
    | inl hNk =>
      rw [(int_ofNat_beq_false_iff kind 20).mpr hNk,
          Anneal.InitLemmas.bool_and_false_left, Anneal.InitLemmas.bool_and_false_left] at hE
      exact hE
    | inr hRng =>
      cases hRng with
      | inl hLo =>
        rw [decide_eq_false (Nat.not_le_of_gt hLo),
            Anneal.InitLemmas.bool_and_false_right, Anneal.InitLemmas.bool_and_false_left] at hE
        exact hE
      | inr hHi =>
        rw [decide_eq_false (Nat.not_le_of_gt hHi), Anneal.InitLemmas.bool_and_false_right] at hE
        exact hE

private theorem body6_verified :
    BodyVerified Captured.program 6 Captured.body_6
      (Spec.specs.safety Captured.body_6.identity) := by
  refine ⟨rfl, rfl, ?_⟩
  intro args hValid _
  have hMatch :
      checkArgsMatch args [.int .i8 false, .int .i8 false, .int .i64 false] = true := hValid
  let ⟨v0, r1, hA1, hV0, hM1⟩ := checkArgsMatch_cons_iff.mp hMatch
  let ⟨v1, r2, hA2, hV1, hM2⟩ := checkArgsMatch_cons_iff.mp hM1
  let ⟨v2, r3, hA3, hV2, hM3⟩ := checkArgsMatch_cons_iff.mp hM2
  cases r3 with
  | cons _ _ => cases hM3
  | nil =>
    subst hA3; subst hA2; subst hA1
    let ⟨s, hs, hv0⟩ := u8_of_checkVal hV0
    let ⟨k, hk, hv1⟩ := u8_of_checkVal hV1
    let ⟨l, hl, hv2⟩ := u64_of_checkVal hV2
    subst hv0; subst hv1; subst hv2
    cases s with
    | zero => exact (b6_hello_stage (by decide) hk (by decide) hl (by decide) b6_s0_run).1.1
    | succ s1 =>
      cases s1 with
      | zero => exact (b6_hello_stage (by decide) hk (by decide) hl (by decide) b6_s1_run).1.1
      | succ s2 =>
        cases s2 with
        | zero => exact (b6_enc_stage (by decide) hk (by decide) hl b6_s2_run).1.1
        | succ s3 =>
          cases s3 with
          | zero => exact (b6_enc_stage (by decide) hk (by decide) hl b6_s3_run).1.1
          | succ s4 =>
            exact (b6_stageGe4_false hs hk hl (Nat.succ_le_succ (Nat.succ_le_succ
              (Nat.succ_le_succ (Nat.succ_le_succ (Nat.zero_le s4)))))).1.1

/-! ## Body 7 (`classify_pair_slot_header`) — Law 8 -/

private noncomputable def predBody7 (lf : SymBool × SymVal) : Bool :=
  (hasAtom lf.1 (atomEqU64 0 0) && isValU8 0 lf.2) ||
  (hasAtom lf.1 (atomNotEqU64 0 0) && (hasAtom lf.1 (atomLtU64 0 3) && isValU8 1 lf.2)) ||
  (hasAtom lf.1 (atomEqU64 0 35) && isValU8 2 lf.2) ||
  (hasAtom lf.1 (atomEqU64 0 107) && (hasAtom lf.1 (atomLeU64 1 Spec.MAX_SAFE_INTEGER) && isValU8 3 lf.2)) ||
  (hasAtom lf.1 (atomEqU64 0 107) && (hasAtom lf.1 (atomNotLeU64 1 Spec.MAX_SAFE_INTEGER) && isValU8 4 lf.2)) ||
  (hasAtom lf.1 (atomNotEqU64 0 0) && (hasAtom lf.1 (atomNotLtU64 0 3) &&
    (hasAtom lf.1 (atomNotEqU64 0 35) && (hasAtom lf.1 (atomNotEqU64 0 107) && isValU8 4 lf.2))))

private theorem body7_paths_ok :
    checkPaths Captured.body_7 50
      [.scalar (.var 0 .i64 false), .scalar (.var 1 .i64 false)] predBody7 = true := rfl

private theorem law8_pair_slot_header (len exp : Nat)
    (hLen : len < Spec.U64_MOD) (hExp : exp < Spec.U64_MOD) :
    (len = 0 →
      Spec.returnsTotal (entryProgForBody Captured.program 7)
        [Spec.u64Val len, Spec.u64Val exp] (Spec.retU8 0)) ∧
    ((1 ≤ len ∧ len ≤ 2) →
      Spec.returnsTotal (entryProgForBody Captured.program 7)
        [Spec.u64Val len, Spec.u64Val exp] (Spec.retU8 1)) ∧
    (len = 35 →
      Spec.returnsTotal (entryProgForBody Captured.program 7)
        [Spec.u64Val len, Spec.u64Val exp] (Spec.retU8 2)) ∧
    ((len = 107 ∧ exp ≤ Spec.MAX_SAFE_INTEGER) →
      Spec.returnsTotal (entryProgForBody Captured.program 7)
        [Spec.u64Val len, Spec.u64Val exp] (Spec.retU8 3)) ∧
    ((len = 107 ∧ Spec.MAX_SAFE_INTEGER < exp) →
      Spec.returnsTotal (entryProgForBody Captured.program 7)
        [Spec.u64Val len, Spec.u64Val exp] (Spec.retU8 4)) ∧
    ((3 ≤ len ∧ len ≠ 35 ∧ len ≠ 107) →
      Spec.returnsTotal (entryProgForBody Captured.program 7)
        [Spec.u64Val len, Spec.u64Val exp] (Spec.retU8 4)) := by
  let env := env2 (Spec.u64Val len) (Spec.u64Val exp)
  have hEnv0 : env 0 = Spec.u64Val len := rfl
  have hEnv1 : env 1 = Spec.u64Val exp := rfl
  have hArgs : ([.scalar (.var 0 .i64 false), .scalar (.var 1 .i64 false)] : List SymVal).map
      (SymVal.eval env) = [Spec.u64Val len, Spec.u64Val exp] := by
    dsimp only [List.map, SymVal.eval]
    rw [eval_var_u64 hLen hEnv0, eval_var_u64 hExp hEnv1]; rfl
  let ⟨lf, hPred, hEv, hExec⟩ := runPaths_check_sound body7_paths_ok env
  rw [hArgs] at hExec
  have hValid := valid_u64_u64 Captured.body_7 rfl hLen hExp
  have hRet := returnsTotal_of_executes (p := Captured.program) (defId := 7) rfl rfl hValid hExec
  unfold predBody7 at hPred
  cases hC0 : (hasAtom lf.1 (atomEqU64 0 0) && isValU8 0 lf.2) with
  | true =>
    have hL0 := hasAtom_eqU64 hLen (by decide) hEnv0 (Anneal.InitLemmas.bool_and_left hC0) hEv
    have hV := isValU8_eval (by decide) (Anneal.InitLemmas.bool_and_right hC0) env
    rw [hV] at hRet
    exact ⟨fun _ => hRet,
           fun h => (by rw [hL0] at h; cases h.1),
           fun h => (by rw [hL0] at h; cases h),
           fun h => (by rw [hL0] at h; cases h.1),
           fun h => (by rw [hL0] at h; cases h.1),
           fun h => (by rw [hL0] at h; cases h.1)⟩
  | false =>
    rw [hC0, bool_false_or] at hPred
    cases hC1 : (hasAtom lf.1 (atomNotEqU64 0 0) && (hasAtom lf.1 (atomLtU64 0 3) && isValU8 1 lf.2)) with
    | true =>
      have hNe0 := hasAtom_notEqU64 hLen (by decide) hEnv0 (Anneal.InitLemmas.bool_and_left hC1) hEv
      have hR1 := Anneal.InitLemmas.bool_and_right hC1
      have hLt3 := hasAtom_ltU64 hLen (by decide) hEnv0 (Anneal.InitLemmas.bool_and_left hR1) hEv
      have hV := isValU8_eval (by decide) (Anneal.InitLemmas.bool_and_right hR1) env
      rw [hV] at hRet
      exact ⟨fun h => False.elim (hNe0 h),
             fun _ => hRet,
             fun h => (by rw [h] at hLt3; exact False.elim (Nat.not_lt_of_ge (by decide) hLt3)),
             fun h => (by rw [h.1] at hLt3; exact False.elim (Nat.not_lt_of_ge (by decide) hLt3)),
             fun h => (by rw [h.1] at hLt3; exact False.elim (Nat.not_lt_of_ge (by decide) hLt3)),
             fun h => False.elim (Nat.not_lt_of_ge h.1 hLt3)⟩
    | false =>
      rw [hC1, bool_false_or] at hPred
      cases hC2 : (hasAtom lf.1 (atomEqU64 0 35) && isValU8 2 lf.2) with
      | true =>
        have hL35 := hasAtom_eqU64 hLen (by decide) hEnv0 (Anneal.InitLemmas.bool_and_left hC2) hEv
        have hV := isValU8_eval (by decide) (Anneal.InitLemmas.bool_and_right hC2) env
        rw [hV] at hRet
        exact ⟨fun h => (by rw [hL35] at h; cases h),
               fun h => (by rw [hL35] at h; exact False.elim (Nat.not_le_of_gt (by decide) h.2)),
               fun _ => hRet,
               fun h => (by rw [hL35] at h; cases h.1),
               fun h => (by rw [hL35] at h; cases h.1),
               fun h => False.elim (h.2.1 hL35)⟩
      | false =>
        rw [hC2, bool_false_or] at hPred
        cases hC3 : (hasAtom lf.1 (atomEqU64 0 107) &&
            (hasAtom lf.1 (atomLeU64 1 Spec.MAX_SAFE_INTEGER) && isValU8 3 lf.2)) with
        | true =>
          have hL107 := hasAtom_eqU64 hLen (by decide) hEnv0 (Anneal.InitLemmas.bool_and_left hC3) hEv
          have hR1 := Anneal.InitLemmas.bool_and_right hC3
          have hExpLe := hasAtom_leU64 hExp (by decide) hEnv1 (Anneal.InitLemmas.bool_and_left hR1) hEv
          have hV := isValU8_eval (by decide) (Anneal.InitLemmas.bool_and_right hR1) env
          rw [hV] at hRet
          exact ⟨fun h => (by rw [hL107] at h; cases h),
                 fun h => (by rw [hL107] at h; exact False.elim (Nat.not_le_of_gt (by decide) h.2)),
                 fun h => (by rw [hL107] at h; cases h),
                 fun _ => hRet,
                 fun h => False.elim (Nat.not_lt_of_ge hExpLe h.2),
                 fun h => False.elim (h.2.2 hL107)⟩
        | false =>
          rw [hC3, bool_false_or] at hPred
          cases hC4 : (hasAtom lf.1 (atomEqU64 0 107) &&
              (hasAtom lf.1 (atomNotLeU64 1 Spec.MAX_SAFE_INTEGER) && isValU8 4 lf.2)) with
          | true =>
            have hL107 := hasAtom_eqU64 hLen (by decide) hEnv0 (Anneal.InitLemmas.bool_and_left hC4) hEv
            have hR1 := Anneal.InitLemmas.bool_and_right hC4
            have hExpGt := hasAtom_notLeU64 hExp (by decide) hEnv1 (Anneal.InitLemmas.bool_and_left hR1) hEv
            have hV := isValU8_eval (by decide) (Anneal.InitLemmas.bool_and_right hR1) env
            rw [hV] at hRet
            exact ⟨fun h => (by rw [hL107] at h; cases h),
                   fun h => (by rw [hL107] at h; exact False.elim (Nat.not_le_of_gt (by decide) h.2)),
                   fun h => (by rw [hL107] at h; cases h),
                   fun h => False.elim (Nat.not_lt_of_ge h.2 hExpGt),
                   fun _ => hRet,
                   fun h => False.elim (h.2.2 hL107)⟩
          | false =>
            rw [hC4, bool_false_or] at hPred
            have hNe0 := hasAtom_notEqU64 hLen (by decide) hEnv0 (Anneal.InitLemmas.bool_and_left hPred) hEv
            have hR1 := Anneal.InitLemmas.bool_and_right hPred
            have hGe3 := hasAtom_notLtU64 hLen (by decide) hEnv0 (Anneal.InitLemmas.bool_and_left hR1) hEv
            have hR2 := Anneal.InitLemmas.bool_and_right hR1
            have hNe35 := hasAtom_notEqU64 hLen (by decide) hEnv0 (Anneal.InitLemmas.bool_and_left hR2) hEv
            have hR3 := Anneal.InitLemmas.bool_and_right hR2
            have hNe107 := hasAtom_notEqU64 hLen (by decide) hEnv0 (Anneal.InitLemmas.bool_and_left hR3) hEv
            have hV := isValU8_eval (by decide) (Anneal.InitLemmas.bool_and_right hR3) env
            rw [hV] at hRet
            exact ⟨fun h => False.elim (hNe0 h),
                   fun h => False.elim (Nat.not_le_of_gt (Nat.lt_of_le_of_lt h.2 (by decide)) hGe3),
                   fun h => False.elim (hNe35 h),
                   fun h => False.elim (hNe107 h.1),
                   fun h => False.elim (hNe107 h.1),
                   fun _ => hRet⟩

/-! ## Top-Level `CrateTheorem` Verification -/

public theorem verify : Expected.claim := by
  refine ⟨rfl, rfl, rfl, rfl, rfl, rfl, ?_, ?_⟩
  · intro id body found
    cases id with
    | zero =>
      have hEq : Captured.body_0 = body := Option.some.inj found
      subst body
      exact body0_verified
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
          | succ id4 =>
            cases id4 with
            | zero =>
              have hEq : Captured.body_4 = body := Option.some.inj found
              subst body
              exact bodyVerified_of_autoVerifyAcyclic found rfl rfl
            | succ id5 =>
              cases id5 with
              | zero =>
                have hEq : Captured.body_5 = body := Option.some.inj found
                subst body
                exact bodyVerified_of_autoVerifyAcyclic found rfl rfl
              | succ id6 =>
                cases id6 with
                | zero =>
                  have hEq : Captured.body_6 = body := Option.some.inj found
                  subst body
                  exact body6_verified
                | succ id7 =>
                  cases id7 with
                  | zero =>
                    have hEq : Captured.body_7 = body := Option.some.inj found
                    subst body
                    exact bodyVerified_of_autoVerifyAcyclic found rfl rfl
                  | succ _ => cases found
  · refine ⟨⟨Captured.body_0, rfl, by decide⟩,
            ⟨Captured.body_1, rfl, by decide⟩,
            ⟨Captured.body_2, rfl, by decide⟩,
            ⟨Captured.body_3, rfl, by decide⟩,
            ⟨Captured.body_4, rfl, by decide⟩,
            ⟨Captured.body_5, rfl, by decide⟩,
            ⟨Captured.body_6, rfl, by decide⟩,
            ⟨Captured.body_7, rfl, by decide⟩,
            law1_crockford,
            law2_mux_frame_len,
            law3_mux_payload_len,
            law4_batch_inner,
            law5_sealed_tunnel_len,
            law6_nonce_monotonic,
            law7_tunnel_frame,
            law8_pair_slot_header⟩

end Proof
