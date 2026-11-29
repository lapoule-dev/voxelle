<!-- SPDX-License-Identifier: MIT OR Apache-2.0 -->
<!-- Copyright (c) lapoule.dev -->

# Status

voxelle is a standalone Rust library, an equivalent of OpenVDB: sparse grids,
the `.vdb` format, the toolkit, and later solvers. It is pure Rust and checked
brick by brick against OpenVDB as the oracle (run in a throwaway container,
never a dependency). The plan and the bricks are in the study,
[`docs/01-vdb-target.md`](01-vdb-target.md).

## Done

| Brick | PR | State |
|---|---|---|
| sparse core tree | #1 | merged |
| CI on the `voxelle-linux` runners | #3 | merged |
| study: OpenVDB as the target | #2 | merged |
| B0 — value types, grids, transforms, metadata | #4 | in review |
| B1 — the `.vdb` reader (`voxelle-vdb`) | #5 | in review, stacked on #4 |

## B1, and next

- B1 reads versions 222–225 (OpenVDB 3.x onwards). It handles every
  compression (none, zip, active mask, Blosc with LZ4, the Blosc decoder in
  Rust), half floats, the ten grid types, every map, every metadata type,
  instances, files with grid offsets, and streams without them.
  - A read is positioned: one grid, by its offset.
  - An optional index box clips the read, with the reference's semantics:
    outside the box is inactive background. Leaf buffers outside the box
    are skipped by their sizes, unread.
  - Refused with a clear error, because no fixture exercises them:
    versions below 222, BloscLZ frames, bit-shuffled frames, point grids,
    and grid types other than the ten.
  - Each of the 18 fixtures written by OpenVDB 14 is checked against what
    OpenVDB reads back, on every grid and every clipped read:
    - the exact node structure and every value;
    - every metadata item;
    - the map parameters, bit for bit.
  - Damaged files are fuzzed and give an error or a grid, never a panic.
  - Not done yet: writing `.vdb` (T1), real production files, delayed
    loading.
- **Next brick**: nothing starts before Laurent agrees the order.

## Decisions waiting for Laurent

- **The order of the bricks**, time axis included (study §8 and §9).
- **The write-path threshold for T1** (study §9.2).
- **Which uses voxelle targets** (study §5.4). This decides whether the
  solver brick (B12) is built, and as which family.

## Notes

- **wasm: later.** It is no longer a requirement or an acceptance criterion
  for B0 and B1. The core stays without GPU, async runtime or global state,
  and keeps pure-Rust dependencies, so wasm stays possible. The existing
  wasm step of `ci.yml` is kept and passes.
- Quality equal to OpenVDB or better is held by design and by tests:
  - the same data model and invariants;
  - the same semantics of the operations, checked against the oracle on
    results, not on timings;
  - `.vdb` read and written bit for bit.
  There is no comparative bench.
