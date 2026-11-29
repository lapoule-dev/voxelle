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

## Next

- **B1**: the `.vdb` reader (`voxelle-vdb`). Versions 221–225, with none,
  zip, active-mask and Blosc compression (Blosc in Rust) and half floats.
  Positioned reads, an optional box, fuzzed. Compared bit for bit with the
  reference reader in the oracle container.
- Nothing else starts before Laurent agrees the order of the bricks.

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
