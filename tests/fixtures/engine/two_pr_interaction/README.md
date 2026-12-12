# Fixture: two PRs, interaction failure

## Story

| PR | Role |
|----|------|
| 1 | Queued first |
| 2 | Queued second |

Both satisfy **A1** (passed PR-level CI before enqueue). Combined batch CI fails with **`CiFailureKind::Interaction`** (**A3**): the breakage appears only when both changes are present.

## Formation (A5)

With `max_batch_size = 2`, PR 1 joins a **forming** batch; PR 2 fills it to capacity and triggers `StartBatch` for `[1, 2]`.

## Expected engine behavior (A4)

Policy: `FavorQueueHeadOnInteraction`.

1. Batch `[1, 2]` fails as interaction.
2. PR **2** is **evicted** with an interaction reason.
3. PR **1** returns to `Pending`, then gets a **solo** batch.
4. Solo batch passes → PR **1** merges.

## Not covered here

- Proving PR 2 would pass solo (effect/CI layer responsibility).
- Tail PR is faulty but head is fine (**A3** reality check).
- Heavy integration tests that never ran on PR heads (**A1** variant).

See [docs/engine-assumptions.md](../../../../docs/engine-assumptions.md).