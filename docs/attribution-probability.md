# Blame updates: scenarios and numbers

Coalesce keeps a **belief** over “which PR broke this batch?” — a normalized probability vector over queued suspects. Updates are **pure math** on evidence the connectors already fetched (import closure, CI log text, probe outcomes). Nothing here calls GitHub or Depot.

## Primitives

| Step | Function | Intuition |
|------|----------|-----------|
| Start batch fails | `CulpritBelief::uniform(suspects, Solo)` | No information yet: equal mass on each PR. |
| Static blame + log | `incorporate_log_odds` | For each PR, multiply odds by `exp(δ)`; then renormalize. |
| Bisect: probe green | `observe_probe_pass` (Solo) | Culprit is **outside** the probe → probe members get 0 mass. |
| Bisect: probe red | `observe_probe_fail` (Solo) | Culprit is **inside** the probe → mass only on probe members. |

Default log-evidence deltas (see `LogEvidenceConfig` in `coalesce-blame`):

- Import-implicated: `δ = ln(2)` (doubles odds)
- Log path:line owned by PR: `δ = ln(1.5)`
- Failed test file owned by PR: `δ = ln(2.5)`

Under **Solo** support, a passing singleton probe is decisive for that PR. Under **Interaction**, probes only shrink or boost mass (mass can remain on passing subsets); the engine picks support from config/context.

---

## Scenario A — Three PRs, no evidence yet

**Queue:** PR 101, 102, 103 batched together. CI fails; you have not parsed logs or imports.

| PR | P(culprit) |
|----|------------|
| 101 | ⅓ |
| 102 | ⅓ |
| 103 | ⅓ |

This matches classic binary bisect before any skew: the planner may split `{101,102}` vs `{103}` or similar.

---

## Scenario B — Signature change (fixture `01-signature-change`)

**Story:** PR 101 changes `close()` to require a new argument and updates callers it sees. PR 102 adds `tests/test_close_once.py`, still calling the old signature. PR 103 only touches shipping.

**Static import blame** (who is in the failure’s import closure?) implicates **101 and 102**, not 103.

**Evidence:** `LogOddsEvidence { deltas: [(101, ln 2), (102, ln 2)] }` — same bump for both implicated PRs.

| Stage | 101 | 102 | 103 |
|-------|-----|-----|-----|
| Uniform prior | 0.333 | 0.333 | 0.333 |
| After log-odds | **0.40** | **0.40** | **0.20** |

Manual check: unnormalized scores `⅓·e^{ln 2} = ⅔` for 101 and 102, `⅓` for 103; divide by `5/3`.

**Next bisect probe:** run CI on **{103} alone**. It passes (shipping change is fine).

| After `observe_probe_pass(&[103])` | 101 | 102 | 103 |
|------------------------------------|-----|-----|-----|
| | **0.50** | **0.50** | **0.00** |

103 is eliminated; the real bug is the 101+102 interaction, but with **Solo** support the engine treats “exactly one guilty PR” and leaves 101 vs 102 tied until a tighter probe or more log signal.

Reference implementation: `coalesce_attribution::example_case_01_signature_change()` and tests in `explain.rs`.

---

## Scenario C — Log stack frame nails one owner

**Story:** Only PR 202 owns `shop/refunds.py`. CI log contains:

```text
FAILED tests/test_refunds.py::test_x
shop/refunds.py:12: ValueError
```

**Import closure:** empty (failure is local to refunds).

**Evidence from `log_odds_from_signals`:**

| PR | δ sources | exp(δ) factor (on prior odds) |
|----|-----------|-------------------------------|
| 202 | failed test file + path line | `e^{ln 2.5 + ln 1.5}` ≈ 3.75× on odds |

With suspects `{201, 202, 203}` and uniform prior, 202’s posterior is already the clear argmax even without import edges — logs compensate when the graph is silent.

---

## Scenario D — One import villain, two innocents

**Story:** PR 501 edits `roles.ts`; 502 and 503 do not touch the failing target’s import graph.

Evidence: only `501 → δ = ln(2)`.

| PR | After evidence |
|----|----------------|
| 501 | **0.50** |
| 502 | 0.25 |
| 503 | 0.25 |

(Again: `⅓·2` vs `⅓` for others → `2:1:1` → `½, ¼, ¼`.)

---

## Scenario E — Singleton probe fails (Solo)

**Belief before probe:** 101 = 0.25, 102 = 0.50, 103 = 0.25.

**Action:** run batch `{102}` only; CI **fails**.

`observe_probe_fail(&[102])` with one member → **102 = 1.0**, others 0.

The merge-queue can evict 102 without further splits.

---

## Scenario F — Multi-PR probe fails (Solo)

**Belief before probe:** 101 = 0.40, 102 = 0.40, 103 = 0.20.

**Action:** run `{101, 102}`; CI **fails** (culprit inside probe, but which one?).

`observe_probe_fail` renormalizes **within** the probe:

| PR | After fail |
|----|------------|
| 101 | 0.50 |
| 102 | 0.50 |
| 103 | 0.00 |

Outside mass goes to zero; inside keeps the previous **relative** weights (here they were equal).

---

## Scenario G — Singleton probe passes (Solo)

Same as scenario B’s last step: any PR in the pass set gets 0; remaining mass scales to sum to 1.

If the probe is **larger** — e.g. pass on `{101, 103}` with prior (0.4, 0.4, 0.2) — both 101 and 103 go to 0, and **102 → 1.0**.

---

## Scenario H — Combined import + log (typical pipeline)

```text
suspect_prs     ← batch members
import_implicated ← coalesce-blame import closure
file_owner      ← path → PR from each PR’s changed_files
ci_log          ← CiLogPort (connector), then digest_ci_log
       ↓
log_odds_from_signals → LogOddsEvidence
       ↓
incorporate_log_odds  → posterior CulpritBelief
       ↓
Engine: plan_from_belief → next StartBatch probe or eviction
```

Connectors only supply `RawCiLog` and metadata; **`build_failure_attribution`** (effects) performs the two pure steps in the middle.

---

## What this does *not* model yet

- **Interaction / N-way** failures (two PRs required together): use `CulpritSupport::Interaction` or `NWay`; probe-pass only down-weights probe members.
- **Flakes / transient CI:** `CiFailureKind::Transient` — belief update may be skipped or down-weighted by policy.
- **Invisible-to-imports** cases (fixtures 08+): log-only or manifest evidence dominates; import δ is empty.

For executable traces, run `cargo test -p coalesce-attribution explain::tests::case_01_scores_match_manual_math`.