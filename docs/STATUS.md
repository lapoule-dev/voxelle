<!-- SPDX-License-Identifier: MIT OR Apache-2.0 -->
<!-- Copyright (c) lapoule.dev -->

# Status

This file is kept on the head branch of the stack.

## Done

| Step | PR | State |
|---|---|---|
| 0 — sparse core tree | #1 `feat/core-tree` | ready for review. On `stl-builder-k8s` at 0dbc637: fmt, test, clippy and wasm green, 13/13 mutants caught. Not merged. |
| 1 — study: OpenVDB as the target | `docs/vdb-target` (`docs/01-vdb-target.md`) | ready for review |

## Next, in order

1. **Step 2 / brick B0**: value types (`Vec3` f32/f64/i32, `f16`,
   bit-packed `bool`/mask leaves) and a named grid with class, vector
   type, transform and metadata, outside the tree core. PR #1's tests stay
   unchanged.
2. **Step 3 / brick B1**: `voxelle-vdb` reader (221–225; none, zip,
   active-mask and Blosc in Rust; half floats), wasm. It is compared
   bit-exactly with the official reader in a throwaway container. The
   samples are downloaded with pinned SHA-256s, never committed.
3. Then steps 4 to 7 (tiles, time and LOD; the GPU layouts; the bench;
   water and clouds), with the bricks of §8 of the study in the agreed
   order.

## Decisions waiting for Laurent

- **The order of the bricks** (study §8). Nothing beyond B0 and B1 starts
  before it is agreed.
- **Water** (§5.3): import first; the solver only once the question "which
  scene needs water that an offline simulator cannot give" is answered.
  That answer picks FLIP/PIC or shallow water.
- **CI runner for this repository**. GitHub's hosted runners are blocked
  ("account is locked due to a billing issue"). The `tuile-linux` scale
  set serves the tuile repository only, and the organisation's Default
  runner group refuses public repositories. The options:
  1. Extend the scale set to the organisation: register it at org level,
     and allow public repositories in its runner group, or give it a
     dedicated group.
  2. Add a second scale set for voxelle.
  3. Keep the BuildKit builder (`scripts/test-on-builder.sh`), which is
     what proves the PRs today.

## Measurements

None yet: the bench is step 6.
