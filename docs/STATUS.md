<!-- SPDX-License-Identifier: MIT OR Apache-2.0 -->
<!-- Copyright (c) lapoule.dev -->

# Status

This file is kept on the head branch of the stack. voxelle is a standalone
Rust library, an equivalent of OpenVDB: sparse grids, the `.vdb` format,
the toolkit, and later solvers. It is pure Rust and checked brick by brick
against OpenVDB as the oracle.

## Done

| Step | PR | State |
|---|---|---|
| 0 — sparse core tree | #1 `feat/core-tree` | ready for review. On `stl-builder-k8s` at 0dbc637: fmt, test, clippy and wasm green, 13/13 mutants caught. Not merged. |
| 1 — study: OpenVDB as the target | #2 `docs/vdb-target` (`docs/01-vdb-target.md`) | ready for review |

## Next, in order

1. **Step 2 / brick B0**: value types (`Vec3` f32/f64/i32, `f16`,
   bit-packed `bool`/mask leaves) and a named grid with class, vector
   type, transform and metadata, as a layer above the tree core. PR #1's
   tests stay unchanged.
2. **Step 3 / brick B1**: `voxelle-vdb` reader (221–225; none, zip,
   active-mask and Blosc in Rust; half floats), wasm. It is compared
   bit-exactly with the official reader in a throwaway container. The
   samples are downloaded with pinned SHA-256s, never committed.
3. Then, in the agreed order (study §8), the bricks B0–B12 and the time
   axis T1–T5 (study §9). The time axis covers immutable versions, cheap
   snapshots through `Arc` blocks, deltas, sequences with `at(t)`, `.vdb`
   sequences as keyframes, and later interpolation by advection. It is
   proposed right after B2: T1–T4 at ranks 4–7, before the writer and B4.
   T5 comes with B9.
4. The GPU layout follows B4, as an optional layer.
5. The tile layer and integration come later (study §11.1). The current
   bricks must still allow them (§11.2): each brick from B2 to B9 is
   tested to give the same bytes when the grid is cut into pieces with
   margins, processed and glued back.

## Decisions waiting for Laurent

- **The order of the bricks**, time axis included (study §8 and §9).
  Nothing beyond B0 and B1 starts before it is agreed.
- **The write-path threshold for T1** (study §9.2): the slowdown allowed
  on writes when nothing is shared, to be set before T1 is measured.
- **Which uses voxelle targets** (study §5.4). The answer decides whether
  the solver brick (B12) is built, and as which family:
  - reading and processing other tools' simulations only;
  - FLIP/PIC liquid and smoke;
  - interactive shallow water.
- **CI runner for this repository.** GitHub's hosted runners are blocked
  ("account is locked due to a billing issue"). The self-hosted
  `tuile-linux` scale set is registered for another repository only, and
  the organisation's Default runner group refuses public repositories.
  The options:
  1. Extend the scale set to the organisation: register it at org level,
     and allow public repositories in its runner group, or give it a
     dedicated group.
  2. Add a second scale set for voxelle.
  3. Keep the BuildKit builder (`scripts/test-on-builder.sh`), which is
     what proves the PRs today.

## Measurements

None yet: the bench against OpenVDB comes after the reader.
