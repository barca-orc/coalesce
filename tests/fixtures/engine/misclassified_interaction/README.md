# Misclassified `Interaction`

**Setup:** PR 2 would fail a **solo** batch (sole bad change). The CI adapter wrongly labels the combined failure as `Interaction` instead of `Unknown`.

**Under `standard` policy:** interaction split runs (no bisect). PR 1 solo-retests and merges; PR 2 is evicted **without** a solo run.

**Outcome:** PR 2 ends evicted — correct by luck if it was truly bad, but **not proven**. If PR 2 were good, this would be a wrongful eviction (see A3).

**Mitigation:** classify failures accurately in the effects layer; use `Unknown` when solo culprit is unclear so bisect runs.