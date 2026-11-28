<!-- SPDX-License-Identifier: MIT OR Apache-2.0 -->
<!-- Copyright (c) lapoule.dev -->

# OpenVDB as the target: what it holds, what "simulating with VDB" means, and the bricks

voxelle is a standalone Rust library meant as an equivalent of OpenVDB:
sparse grids, the `.vdb` format, the toolkit, and later solvers. This
study fixes what parity with OpenVDB means, and in what order to reach
it. It also answers two questions asked of the project:

- what "OpenVDB runs water simulations" actually covers;
- whether voxelle should read the simulations other tools make, run its
  own, or both.

**The decision this study builds on:** everything is in Rust, brick by
brick. Shipped code depends on no C++ OpenVDB: no FFI, no bindings, and no
C compression library where a Rust one exists. OpenVDB stays the
**reference**. It is the reference for the format (`.vdb` reading and
writing), and its tools are the reference for behaviour: each brick is
compared with the official tool on the same input. That comparison runs in
a throwaway container on the builder or in CI, and OpenVDB is never a
dependency.

## 0. Sources and how they were read

Unless stated otherwise, every statement about OpenVDB comes from its
sources and its bundled documentation. They were read at commit
`f28614d90ce0` of `github.com/AcademySoftwareFoundation/openvdb`
(2026-11-20; `CMakeLists.txt` says 14.0.0; `doc/changes.txt` dates 14.0.0
to 2026-10-29). The files read:

| Topic | Files |
|---|---|
| licence | `LICENSE` (Apache-2.0), `README.md` (re-licensing from MPL-2.0 completed) |
| grid and tree types | `openvdb/openvdb/openvdb.h` (`BoolTree` … `Vec3STree`, `GridTypes`), `openvdb.cc` (registration) |
| grid classes, vector types | `openvdb/openvdb/Types.h` (`GridClass`, `LEVEL_SET_HALF_WIDTH`, `VecType`) |
| per-grid metadata | `openvdb/openvdb/Grid.h` and `Grid.cc` (`META_*` and their key strings), `Metadata.h`, `doc/doc.txt` §Grids |
| transforms | `openvdb/openvdb/math/Maps.h` (the registered maps) |
| file header, versions | `openvdb/openvdb/io/Archive.cc` (`readHeader`, `writeHeader`), `version.h.in` (`OPENVDB_FILE_VERSION*`) |
| grid descriptors, half | `openvdb/openvdb/io/GridDescriptor.cc` (`_HalfFloat` suffix) |
| compression | `openvdb/openvdb/io/Compression.h` (flags, the seven mask-compression codes), `Compression.cc` (Blosc parameters) |
| codecs (13.2+) | `openvdb/openvdb/io/Codec.h`, `doc/changes.txt` (14.0.0 highlights) |
| bool leaves | `openvdb/openvdb/tree/LeafBuffer.h` (`LeafBuffer<bool>` is a `NodeMask`) |
| simulation building blocks | `openvdb/openvdb/tools/` headers: `LevelSetAdvect.h`, `LevelSetTracker.h`, `VolumeAdvect.h`, `VelocityFields.h`, `PoissonSolver.h`, `ParticlesToLevelSet.h`, `PotentialFlow.h`, `FastSweeping.h`, `MultiResGrid.h`, `LevelSetFilter.h`, `Interpolation.h`; `math/ConjGradient.h`, `math/Operators.h`; `points/PointRasterizeTrilinear.h` |
| what the project says about itself | `doc/faq.txt` (§Why use, §Level sets, §Compare), `doc/math.txt` (§Staggered velocity grids) |
| how a "remove divergence" step is built | `openvdb_houdini/openvdb_houdini/SOP_OpenVDB_Remove_Divergence.cc` |
| the official command-line tools (oracles) | `openvdb_cmd/` (`vdb_print`, `vdb_tool`, `vdb_lod`, `vdb_render`), `vdb_tool/include/Tool.h` (its actions); `openvdb/openvdb/python/pyOpenVDBModule.cc` |
| NanoVDB | `nanovdb/nanovdb/NanoVDB.h` (`GridType`, `GridClass`) |

What other tools do (Houdini, Blender, EmberGen), and where the sample
files and their licences come from, is in §4 and §7. Each fact there
carries the URL of the page it was read from. A fact taken from a search
summary, without the page being read, is marked *(unread)*.

## 1. What OpenVDB is

OpenVDB is two things. It is a **C++ library**: the tree, accessors,
samplers, and a large toolkit of volumetric operations, multithreaded with
TBB. It is also a **file format**, `.vdb`. The format has no written
specification: `io/Archive.cc`, `io/Compression.*` and each node's
`readTopology`/`readBuffers` are the specification. From 13.2 these moved
behind a per-grid-type *codec* framework (`io/Codec.h`); the bytes on disk
are unchanged, and the file version is still 225.

Its own FAQ calls it "developed for general-purpose volumetric processing
and numerical simulation", and also "optimized for numerical simulations,
multithreaded volume compositing, near real-time boolean CSG operations,
fast random and sequential data access and voxelization of points and
polygons" (`doc/faq.txt`). "Optimized for numerical simulations" means a
data structure and a set of operators for simulators to build on. It does
not mean a simulator, as §3 shows.

### 1.1 Grid value types

These are the types registered by `openvdb::initialize()` (`openvdb.h`,
`GridTypes`): all on the 5-4-3 tree, which is voxelle's default shape.

| OpenVDB grid | Value | Typical content | voxelle today |
|---|---|---|---|
| `FloatGrid` | f32 | density, temperature, level set (SDF) | yes |
| `DoubleGrid` | f64 | precise SDFs | yes |
| `HalfGrid` | IEEE half | compact density (file version 225; in-memory and I/O support from OpenVDB 13.0, `doc/changes.txt`) | **no** |
| `Int32Grid`, `Int64Grid` | i32, i64 | labels, indices | yes |
| `UInt32` tree | u32 | indices | yes |
| `BoolGrid` | bool, **bit-packed** (a leaf's values are a 512-bit mask, `LeafBuffer<bool>`) | flags | values stored as one byte each |
| `MaskGrid` | no value, only the active state | topology, regions | no type (can be `bool`) |
| `Vec3SGrid` (`Vec3fGrid`) | 3 × f32 | **velocity**, colour, normals | **no** |
| `Vec3DGrid`, `Vec3IGrid` | 3 × f64, 3 × i32 | precise vectors, closest points | **no** |
| `Vec2*` trees | 2 × … | declared, not registered as grids | no |
| `PointDataGrid`, `PointIndexGrid` | points (attributes in leaves) | particles | out of scope |

`Grid::setSaveFloatAsHalf()` writes a float grid as half floats: the grid
type gains the suffix `_HalfFloat` (`GridDescriptor.cc`), and the values
are read back as f32. **OpenVDB has no quantisation** in the `.vdb`
format. The 4, 8, 16 and N-bit quantised float types (`Fp4`, `Fp8`,
`Fp16`, `FpN`) are **NanoVDB** types (`NanoVDB.h`, `GridType`). They
matter for the GPU layouts (§6), not for the files.

### 1.2 Grid classes

`GridClass` (`Types.h`) has four values: `GRID_UNKNOWN`, `GRID_LEVEL_SET`,
`GRID_FOG_VOLUME` and `GRID_STAGGERED`. The class is stored as
string metadata (`class`). It says how the values are read:

- **Level set**: a narrow-band signed distance, negative inside. The
  background is the band's outer distance. The default half width is
  `LEVEL_SET_HALF_WIDTH = 3` voxels. Water surfaces and solids use it.
- **Fog volume**: a density, 0 outside (the background), active voxels
  above 0. Smoke, clouds and fire use it.
- **Staggered**: a vector grid whose components live on the cell faces (a
  MAC grid). Per `doc/math.txt`, "the first element of the vector is
  identified with the (i−½, j, k) face", and likewise for the other two.
  Simulation velocities use it. Every sampler has a staggered variant
  (`StaggeredBoxSampler` …, `Interpolation.h`).

`VecType` (`Types.h`) says how a vector grid transforms: invariant,
covariant, covariant-normalise, contravariant relative (velocities),
contravariant absolute (positions). NanoVDB extends the classes with
point, topology, index and other kinds, which are not file classes.

### 1.3 Transform

Each grid carries an index-to-world map. The registered maps
(`math/Maps.h`) are:

- `TranslationMap`;
- `ScaleMap`, `UniformScaleMap`;
- `ScaleTranslateMap`, `UniformScaleTranslateMap` (the common case:
  voxel size plus origin);
- `UnitaryMap`, `AffineMap`;
- `NonlinearFrustumMap`, for camera-aligned volumes.

All are f64. A voxel's world position is the map applied to its integer
index, with the voxel centre at the integer index (`doc/doc.txt`).

For voxelle, the map is the **local frame**. World positions are f64 up
to the map, and f32 is used only relative to it (§6). The tree stays in
integer index space.

### 1.4 Metadata

Metadata is typed key/value pairs (`Metadata.h`, `TypedMetadata<T>`): at
file level, and per grid. The types are string, bool, i32, i64, f32, f64,
vectors and 4×4 matrices. The keys that OpenVDB itself writes (`Grid.h`)
are:

- `class`, `name`, `creator`, `is_saved_as_half_float`, `is_local_space`
  and `vector_type`;
- the file statistics `file_bbox_min`, `file_bbox_max`,
  `file_compression`, `file_mem_bytes` and `file_voxel_count`, which are
  computed on write and readable without loading the tree
  (`readAllGridMetadata`);
- `file_delayed_load`.

Producers add their own keys; Blender's are in §4.2. A reader keeps
unknown metadata as opaque bytes, which OpenVDB also does
(`UnknownMetadata`).

### 1.5 Several grids per file, instancing

A file holds any number of grids, each with a descriptor: its name, its
type and its offsets. Names need not be unique: `density[1]` is the second
grid named `density` (`doc/doc.txt`). A grid may also be an **instance**
of another grid's tree, with its own transform and metadata (file version
216, `OPENVDB_FILE_VERSION_GRID_INSTANCING`). A smoke cache is typically
one file per frame, holding `density`, `temperature`, `flame` and `vel`
grids.

### 1.6 Compression

The flags are per grid from file version 222 (`Compression.h`):

| Flag | Meaning |
|---|---|
| `COMPRESS_NONE` | raw value buffers |
| `COMPRESS_ZIP` (0x1) | zlib on internal and leaf value buffers |
| `COMPRESS_ACTIVE_MASK` (0x2) | a node's inactive values are not written when there are at most two distinct ones. A per-node code (seven cases, `NO_MASK_OR_INACTIVE_VALS` … `NO_MASK_AND_ALL_VALS`) says how to rebuild them. Lossless. |
| `COMPRESS_BLOSC` (0x4) | Blosc on the value buffers |

The Blosc parameters OpenVDB writes (`Compression.cc`, `bloscCompress`)
are:

- compression level 9;
- byte shuffle, `typesize = sizeof(float)`;
- the **LZ4** codec;
- one block for the whole buffer (`blocksize = inBytes`);
- one thread.

A 512-voxel f32 leaf is therefore one Blosc-1 frame holding one block: a
16-byte header, then the byte-shuffled data as LZ4 streams. Depending on the
Blosc version that wrote it, the block may be split into one stream per
byte of the type, and it may be stored raw when compression did not pay
(header flags; to be confirmed on real files in step 3). A Rust reader needs three things for it, none of them in C:
LZ4 block decompression (an established pure-Rust crate, `lz4_flex`), the
unshuffle (a transpose of bytes), and the header. From 14.0, OpenVDB
vendors Blosc into the library ("Blosc is no longer an external
dependency", `doc/changes.txt`). Blosc is one codec among others in the
library itself.

Half floats (§1.1) are the only lossy form a `.vdb` file has.

### 1.7 File versions

The current file version is **225** (`OPENVDB_FILE_VERSION_HALF_GRID`).
OpenVDB 14 refuses files older than 221 ("VDB file version < 221 … is no
longer supported", `Archive.cc`). The steps that matter to a reader are:

- 222: per-grid compression and node-mask compression;
- 223: Blosc;
- 224: multi-pass I/O (points);
- 225: half grids.

voxelle reads 221–225, the range OpenVDB itself reads.

### 1.8 Time

**The format has no time.** There is no time axis, no time metadata in
`Grid.h`, and no per-frame structure. A simulation is a **sequence of
files, one per frame**, named by the producer with a frame number. Their
grids normally share names and transforms. Their topologies differ from
frame to frame, since a simulation's active region moves. Interpolating
between two frames, sub-frame motion blur and retiming are the reader's
business, done with the velocity grid. Renderers do this when they
motion-blur a VDB with its `vel` grid.

For parity, voxelle reads a sequence as what it is, files, and evaluates
between frames with the same tools OpenVDB offers: advection by the
velocity grid (B9, §5.2). Beyond parity, voxelle has a native time axis:
frames as immutable versions sharing structure, and evaluation at any
instant (§9).

### 1.9 NanoVDB

NanoVDB (in the same repository, Apache-2.0) is a read-only, pointer-free
linearisation of the same tree into one buffer, for GPUs. Each node holds
its min, max, average and standard deviation. Its FAQ lists CUDA, OpenCL, OpenGL, DX12,
OptiX, Vulkan, HLSL and GLSL, says WebGL support is in progress, and
describes a static topology. Those three points are *(unread)*: the FAQ
page refused automated fetches. No WebGPU/WGSL support is mentioned. It is
what voxelle's linear GPU layout (§6) is modelled on. It is a
separate format, `.nvdb`. Reading `.nvdb` is not on the plan: `.vdb` is
what producers write.

## 2. What voxelle must support to be a citizen of that ecosystem

1. **Read** `.vdb` versions 221–225: every registered non-point grid type
   (§1.1), every compression (§1.6), half floats, every map (§1.3), every
   metadata type (§1.4), several grids per file and instances. Topology,
   values, active states and the background must be bit-identical to the
   official reader.
2. **Write** `.vdb` that the official tool reads back to the same values.
   This is justified for three reasons:
   - voxelle *produces* grids: filtered, resampled or advected grids,
     and later simulation output. Those must be readable by Blender,
     Houdini and renderers.
   - The writer is how test fixtures are made small and exact, instead of
     committing large third-party files.
   - Round trips (write → official `vdb_print`/Python reader → compare)
     test the reader from the other side.

   The writer comes after the reader, with zip and no compression first,
   then Blosc (LZ4 *compression* is in the same Rust crate).
3. **Model** grids as OpenVDB does: a named grid with a class, a vector
   type, a transform and metadata, over a tree. That model is a layer
   above the tree core, which stays index-space only (step 2).

## 3. "Simulating water with VDB": what the library provides, and what it does not

OpenVDB ships the **operators** a simulator is built from. It ships
**no solver**: no time-stepping loop, no particle system, no boundary
handling for a free surface, no viscosity or surface tension. The term
FLIP appears in its tools only as a use of one rasterisation routine:
`points/PointRasterizeTrilinear.h` is "a key method used in PIC/FLIP style
simulations". In the governance notes, FLIP appears only in a TSC
discussion of a paper that compares itself to OpenVDB
(`tsc/meetings/2025-09-10.md`).

| What a liquid simulation needs | In OpenVDB (file) | Note |
|---|---|---|
| Particles carrying the liquid, moved by the grid velocity | `PointDataGrid` storage, `PointAdvect.h` (moves points through a velocity grid) | no seeding, reseeding or collisions |
| Particle → grid velocity transfer (P2G) | `PointRasterizeTrilinear.h` (trilinear hat weights, staggered option) | "key method used in PIC/FLIP" |
| Pressure projection (make the velocity divergence-free) | `PoissonSolver.h` (solve ∇²x = b on the active voxels, with Dirichlet/Neumann boundary callbacks), `math/ConjGradient.h` (PCG, Jacobi and incomplete-Cholesky preconditioners) | the Houdini "Remove Divergence" node builds exactly this: a collider, the boundary conditions, `solveWithBoundaryConditionsAndPreconditioner`, then subtracting the pressure gradient |
| Grid → particle transfer, FLIP/PIC blend | — | not in the library |
| Advecting the surface | `LevelSetAdvect.h` (hyperbolic advection of a narrow band in an external velocity field; spatial scheme HJWENO5 by default, TVD-RK2 in time) | the velocity field is a functor of position and time |
| Keeping the level set a distance field | `LevelSetTracker.h` (narrow-band tracking, "the building-block for most level set computations that involve dynamic topology"), `FastSweeping.h` (Eikonal re-distancing, fog↔SDF, extension of a field off the surface) | |
| Surface from particles | `ParticlesToLevelSet.h` ("too noisy and blobby" without `LevelSetFilter` post-processing, by its own note) | the usual way a FLIP result becomes a renderable surface |
| Advecting density or velocity | `VolumeAdvect.h`: semi-Lagrangian SEMI, MID, RK3, RK4, MacCormack, BFECC, with CLAMP/REVERT limiters, collocated or staggered velocity | smoke and cloud advection |
| Flow around an obstacle without simulating | `PotentialFlow.h` (Laplace's equation; "a global wind field around the collider") | wind around obstacles |
| Level of detail | `MultiResGrid.h` ("intended as a means to efficiently compute LoD levels for applications like rendering") | |
| Scripted per-voxel kernels | OpenVDB AX (`vdb_ax`) | a language of its own; not a target |

So, accurately: **OpenVDB is the standard container for simulation
caches, and a toolkit good enough to write a simulator on.** The
simulators that exist are separate products, and their output is a
sequence of `.vdb` files:

- Houdini: FLIP liquids and Pyro smoke and fire (§4.1).
- Blender: Mantaflow (§4.2).
- EmberGen (§4.3).

They pick their own particle count, solver, boundaries and parameters, and
hand over the result as a level set (`surface`) and/or a density, with a
velocity grid. In Houdini, the FLIP particles become a surface through VDB
nodes (§4.1): the library's particles → level set and filters are the
last step of the producer's pipeline, not its solver.

## 4. The producers

### 4.1 Houdini

- **FLIP** is a hybrid particle/grid solver: "all fluid data is stored in
  the particles", and the pressure projection runs on a temporary grid
  built as needed. Among its outputs is a surface field
  (<https://www.sidefx.com/docs/houdini/nodes/sop/flipsolver.html>, the
  first part of the page read). The page does not say whether the solver
  uses OpenVDB internally. The "Gas OpenVDB" DOP page returned 404, so that
  is **not verified**.
- The **surface** reaches VDB through *Particle Fluid Surface*, whose
  "Convert To" offers "Surface VDB" (an SDF after surfacing and filtering)
  or polygons
  (<https://www.sidefx.com/docs/houdini/nodes/sop/particlefluidsurface.html>).
  It also reaches VDB through *VDB from Particles*: a signed or unsigned
  distance VDB, a fog VDB, or both, plus per-point attribute VDBs
  (<https://www.sidefx.com/docs/houdini/nodes/sop/vdbfromparticles.html>).
  That node is the From Particles node of `openvdb_houdini`, i.e. B7 below.
- **Pyro** (smoke, fire): fields `density`, `temperature`, `flame`, `vel`.
  "Sparse" is the default simulation type. The output tab exports fields,
  with `vel.x/y/z` mergeable into one vector VDB. "Use 16bit Float" halves
  memory, and the VDBs are 16-bit only when saved
  (<https://www.sidefx.com/docs/houdini/nodes/sop/pyrosolver.html>). So
  half-float files are the norm, not the exception.
- The File Cache and ROP Geometry `.vdb` export pages were not read.

### 4.2 Blender (Mantaflow)

From the manual's source,
<https://projects.blender.org/blender/blender-manual/raw/branch/main/manual/physics/fluid/type/domain/cache.rst>
(the rendered manual refused automated fetches):

- Cache formats: "Uni Cache" (Blender's own, one `.uni` per simulation
  object), and **OpenVDB**, where "all simulation objects (i.e. grids and
  particles) are stored in a single `.vdb` file per frame".
- Compression, OpenVDB only: Zip, Blosc or None.
- Precision, OpenVDB only:
  - Full: 32-bit;
  - Half: 16-bit;
  - Mini: "mini float precision (8-bit) where possible", else 16-bit.

  Since `.vdb` grids have no 8-bit float (§1.1), Mini presumably applies
  to point attributes, which have their own codecs. **Not verified**: the
  first Mini file read will tell.
- Not read: the grid names Mantaflow writes (`density`, `flame`, `heat`,
  `vel`, and a liquid level set, presumably), and the file naming per
  frame. The reader will learn both from a real cache, which a free
  producer makes on demand (Blender is GPL software; its *output* carries
  no licence of its own).

### 4.3 EmberGen and others

- JangaFX publishes 15 free VDB animation packs: "These free VDB
  simulations are licensed as CC0 (Public Domain)"
  (<https://jangafx.com/software/embergen/download/free-vdb-animations>).
  Sizes range from 59 MB (*Small Camp Fire*, 200 frames) to 6.6 GB. *Simple
  Fire* is 64.7 MB for 101 frames, and the *Cloud Pack* is 104 MB for 10
  variations. These are the animated test sequences: sequence reading, and advection between frames (B9).
- Pure-Rust fluid solvers, for completeness (crates.io metadata read):
  - `salva3d` (Apache-2.0) is particle-based, SPH-style, not FLIP.
  - `blub` (MIT) is a wgpu FLIP/APIC experiment, not a library.
  - No mature pure-Rust FLIP crate was found.

## 5. Simulations: import first, then the bricks, then solvers

### 5.1 What a simulation looks like in `.vdb`

- **A liquid** (splash, wave, waterfall) is a level set (`GRID_LEVEL_SET`,
  the liquid surface). It usually comes with a velocity grid (`vel`, often
  staggered), and sometimes with foam, spray or whitewater as points or as
  a fog grid.
- **Smoke, fire and simulated clouds** are fog volumes (`density`, and
  `temperature` or `flame`) with a `vel` grid.
- **An authored cloud** is one static density grid, often at several
  resolutions; the production cloud data set of §7.2 is one.
- **In every case**, an animation is one file per frame (§1.8).

### 5.2 Stage A: read and evaluate simulations made elsewhere

This is what a library equivalent to OpenVDB must do before anything
else. It is also what every consumer of a simulation cache needs:

1. a `.vdb` reader (B1);
2. grids with class and transform (B0);
3. a sequence read as files, one grid set per frame;
4. trilinear and quadratic sampling, and the gradient, which gives a level
   set's normal as ∇φ/|∇φ| (B2, B3);
5. per-node min/max (B4), which lets a ray skip empty space. A level set
   can then be sphere-traced, marching by φ itself, which is a distance.
6. values between frames, by one of two methods:
   - advect the frame-*n* grid by its velocity over Δt (semi-Lagrangian,
     B9);
   - blend the two neighbouring frames, each advected towards the
     instant: forward from *n*, backward from *n+1*.

   Linearly blending two level sets of different topology makes holes
   and ghosts. Blending after advection does not, to first order.
7. optionally, a mesh from the level set (B8) for hosts that want
   triangles.

- **Cost:** B0–B4 and B9.
- **Risk:** low. Every brick has an exact oracle (the official reader, the
  official samplers, `vdb_tool`), and the inputs are real files.

### 5.3 Stage B: the toolkit

These are the bricks of §8 in the agreed order. Each one is a capability
OpenVDB has, has its own value with no solver on top, and is checked
against its OpenVDB counterpart:

- filters and morphology;
- resampling and CSG;
- particles and meshes ↔ level sets;
- level set and volume advection;
- Poisson and potential flow.

### 5.4 Stage C: solvers (brick B12)

A grid liquid solver (FLIP/PIC) is, in order:

1. particle seeding and reseeding;
2. particle → grid transfer;
3. forces;
4. boundary conditions against solids (colliders as level sets, from
   meshes by B8);
5. pressure projection: PCG on the liquid's active voxels (B10), with the
   free-surface Dirichlet condition and ghost-fluid treatment;
6. grid → particle transfer with the FLIP/PIC blend;
7. particle advection;
8. surface reconstruction: particles → level set (B7), filter (B5),
   re-distance (B9);
9. time-step control (CFL);
10. viscosity and surface tension, if wanted.

A smoke solver reuses steps 3, 5 and 9 with volume advection (B9) instead
of particles. A shallow-water (heightfield) solver is a different, 2.5D
family, much cheaper.

**The generic frame for any solver in voxelle:**

1. **A CPU reference first**:
   - deterministic: same inputs, same bytes, native and wasm, single- or
     multi-threaded;
   - built only from the bricks, so every step under it already has an
     OpenVDB oracle.
2. **A physical validation bench.** Two correct solvers diverge after a few
   steps, so a whole simulator has no bit-exact oracle. The bench runs
   standard cases with stated tolerances:
   - dam break: front position against time;
   - hydrostatic tank at rest: velocity stays below ε;
   - standing wave: period;
   - volume or mass conservation;
   - Enright-like advection;
   - divergence after projection.

   It also compares statistics with a reference simulator's export on the
   same scene (Blender Mantaflow is free and writes `.vdb`, §4.2).
3. **An optional GPU port**, measured against the CPU reference. Where the
   operations are deterministic it must match bit for bit; otherwise
   within the tolerance of the physical bench.

- **Cost:** large. The bricks under it are the bulk of §8. Bringing the
  solver itself to the quality of the established ones is months of work,
  mostly tuning and validation, not code.
- **Risk:** high, because of the missing whole-simulator oracle.
- **Where it runs:** on a CPU, a browser or a phone can afford small
  domains (a few 10⁵ active voxels) at interactive rates, at best. Larger
  domains at interactive rates need a GPU compute path, which WebGPU and
  native have and WebGL2 does not.

**Open question for Laurent, not settled here:** which uses voxelle targets
decides whether B12 is built, and as which family:

- reading and processing other tools' simulations only (stages A and B);
- a FLIP/PIC liquid and smoke for offline or desktop use;
- an interactive shallow-water solver that runs on every target.

The bricks are the same for all three.

### 5.5 Clouds and weather

A cloud volume is a fog volume, so stages A and B apply unchanged:
density, an optional `vel` grid, sequences, advection by a wind field
(B9), and per-node statistics for skipping empty space. A wind field
around relief is potential flow (B11). Microphysics and atmospheric
solvers are weather models, and are out of scope for a sparse-grid
library.

## 6. Requirements on the library itself: everywhere

voxelle is meant to run wherever its users run: in the browser (wasm,
WebGL2 or WebGPU), on desktop, on mobile, in a headset, and offline on a
server. That puts four rules on the library:

- **The core has no GPU, no async runtime and no heavy dependency, and it
  compiles to `wasm32-unknown-unknown`.** Every brick is CPU code a browser
  can run. Every dependency is pure Rust and wasm-capable (§7.4); a brick
  that cannot meet this is flagged before it is written.
- **Determinism.** The same inputs give the same bytes on every target.
  Time-dependent operations (advection, sub-frame values) are closed-form
  functions of the frame time, never accumulated frame to frame. This is
  what makes results comparable across targets, and tests exact.
- **f64 for world positions, f32 only after the local frame.** The
  transforms are f64 (§1.3). Positions relative to a grid's transform can
  be f32. The tree itself stays in integer index space.
- **Two GPU layouts, as optional layers outside the core:**
  1. a linear buffer of the tree (`compact()`), NanoVDB-like, for storage
     buffers and compute (WebGPU, native);
  2. an atlas of 8³ bricks in a 3D texture plus an indirection table, for
     APIs with `sampler3D` but no storage buffers or compute (WebGL2).

  Both use the same offsets, are read in WGSL and GLSL, and are checked
  against a CPU reference of the decoding. Both are pools of fixed-size
  bricks, so a host can bound GPU memory by counting bricks. The layouts
  are a static upload of a grid; streaming bricks in and out belongs with
  tiling, later (§11).

## 7. Test data and licences

**Rule for all of them:** nothing third-party is committed. Tests that use
them are `#[ignore]`d by default and run in a dedicated CI job, which
downloads each file and checks its pinned SHA-256 before use. Committed
fixtures are tiny, and voxelle writes them itself once the writer exists.
Before then, they are written by the official library in the test
container, from a script in the repository.

### 7.1 The official OpenVDB samples

- <https://www.openvdb.org/download/> lists 24 sample files, served from
  the Git LFS store of `github.com/AcademySoftwareFoundation/openvdb-website`
  (`download/models/`). Sizes: `sphere`, `cube` and `icosahedron` 1 MB,
  `smoke` 2 MB, `torus` 4 MB, `bunny` 11 MB, `fire` 23 MB, `smoke2` 28 MB,
  `explosion` 72 MB, `bunny_cloud` 74 MB, and larger.
- **The download page states no licence for the files.** It credits NASA
  3D Resources and the Stanford 3D Scanning Repository for some source
  meshes. The repository's own licence is **CC-BY-4.0** (`LICENSE.txt`,
  GitHub's licence API).
- `www.openvdb.org/license/` still says MPL-2.0, which is stale: the code's
  `LICENSE` is Apache-2.0, and `README.md` says the re-licensing from
  MPL-2.0 is complete (`RE-LICENSE_NOTE.txt`).
- **Choice:** download, never commit. Credit the repository under
  CC-BY-4.0. Prefer the samples that are not derived from third-party
  meshes: the procedural shapes (`sphere`, `cube`, `torus`, `icosahedron`)
  as level sets, and the simulations (`smoke`, `smoke2`, `fire`,
  `explosion`) as fog volumes with several grids. Mesh-derived samples
  (`bunny`, `armadillo`, `dragon` …) are used only if a question needs
  them, and with their source's terms checked first.

### 7.2 The production cloud data set

- The cloud data set at <https://disneyanimation.com/resources/clouds/> is
  one 3 GB zip, `wdas_cloud.zip`. Its contents, per `Cloud_Readme.pdf`, are
  the full-resolution density cloud plus half, quarter, eighth and
  sixteenth resolutions, and a reference render.
- `License_Cloud.pdf` (read) says: "licensed under the Creative Commons
  Attribution-ShareAlike 3.0 Unported License".
- **Choice:** download on demand, in the dedicated job only, with
  attribution. Never committed, since share-alike would bind derived data.
  It is the reference for clouds: the sixteenth and eighth resolutions for
  correctness, the full resolution for the bench.

### 7.3 Animated sequences

The JangaFX packs (CC0, §4.3), *Simple Fire* or *Small Camp Fire*, test the
reading of sequences and advection between frames: one file per frame, changing topology, velocity grids.

### 7.4 Rust crates for the I/O path

The pure-Rust options for the I/O path:

| Need | Choice | Why |
|---|---|---|
| zlib (`COMPRESS_ZIP`) | `flate2` with its default pure-Rust backend (`miniz_oxide`) | established, wasm, MIT/Apache |
| LZ4 inside Blosc | `lz4_flex` | established, pure Rust, `no_std`-capable, MIT |
| the Blosc-1 frame (header, unshuffle) | **written in voxelle-vdb**: a 16-byte header and a byte transpose, about 150 lines with tests | see below |
| half floats | `half` | established, MIT/Apache |
| vectors and transforms | `glam` (`DVec3`, `DMat4` for the maps) | the project's rule |

The pure-Rust Blosc crates found (crates.io and READMEs read) were
rejected for now:

- `blusc` 0.0.7: BSD-3, a port of c-blosc2, "largely LLM-generated",
  Blosc-1 frame decompression not documented.
- `blosc2-pure-rs` 0.2.4: Blosc-1 not checked.
- `omnizip-blosc` 0.21: young, not checked.
- `blosc-rs`, `blosc` and `blosc-src` bind the C library, which is
  excluded.

OpenVDB writes a single, narrow profile of Blosc-1 (§1.6), so the frame
decoder is small and testable against the official files. That is less
risk than a young general crate. The choice is revisited if a file in the
wild uses another Blosc-1 codec (BloscLZ, Zstd): the header names the
codec, and the reader reports an unsupported codec as an error, never as
wrong values. The bench measures this decoder against the C one in the
oracle container.

### 7.5 Sparse linear algebra

Crate metadata and docs.rs were read for B10; wasm compatibility was
**not verified** for any of them:

- `faer` 0.24 (MIT, widely used): has a matrix-free
  `conjugate_gradient` with a caller-provided preconditioner. `rayon` is
  optional.
- `faer-precond` 0.2 (Jacobi, ILU(0), IC(0)): too young to depend on.
- `sprs` 0.11 and `nalgebra-sparse` 0.12: established sparse matrices.
  Whether they have iterative solvers is not checked.

B10's first task is a wasm check of `faer`'s CG. With a Jacobi
preconditioner (a diagonal, a few lines), it is the likely answer. The
Laplacian is applied matrix-free on the tree, so no sparse matrix needs to
be assembled.

## 8. The bricks

Each brick is an independent, testable Rust unit, implemented after the
bricks it depends on. Its **oracle** is the official OpenVDB output on the
same input, produced in a throwaway container on the builder or in CI:

- `vdb_print` and `vdb_tool` from `openvdb_cmd`;
- the Python module;
- for a library function with no command, a short C++ driver of the
  official library. That driver lives in the test container, is test-only,
  and only *calls* the library: it never reimplements anything.

"Bit-exact" means equal bits. "ε" means a stated tolerance, justified by
the arithmetic (a different but correct summation order), recorded with
the test.

Sizes are estimates of Rust lines with tests, for planning only.

| # | Brick | Depends on | Size | Risk | Oracle | Acceptance |
|---|---|---|---|---|---|---|
| **B0** | **Value types and grids**: `Vec3<f32/f64/i32>`, `f16` (via `half`), bit-packed `bool`/mask leaves, a named `Grid` with class, vector type, transform (the maps of §1.3, in f64) and typed metadata, outside the tree core | PR #1 | 0.8–1.2 k | low | `vdb_print -l -m` on files written by the official library | PR #1's 16 tests unchanged. Every map's index↔world agrees with OpenVDB's at sample points (ε = 1 ulp of f64 per op). Bool leaves use 64 B. |
| **B1** | **`.vdb` reader**: header, metadata, descriptors, instances, root/internal/leaf topology and buffers, versions 221–225, none/zip/active-mask/Blosc (Blosc-1 + LZ4 + unshuffle in Rust), half → f32, no C, wasm | B0 | 2–3 k | medium: no written spec, malformed input (OpenVDB 14 fixed out-of-bounds reads in its own reader) | the official reader in a container dumps every grid (topology, values, active states, background, metadata, transform) to a neutral form | **bit-exact** on every official sample and on fixtures covering each type × compression × half. Never panics on truncated or mutated files (fuzz corpus, bounded allocations). `cargo check --target wasm32-unknown-unknown`. |
| **B1w** | **`.vdb` writer**: none/zip first, then Blosc; half on request | B1 | 1–1.5 k | low | the official reader reads back our files | official read-back bit-exact; our reader ∘ our writer the identity; files written by OpenVDB → us → OpenVDB unchanged in values |
| **B2** | **Sampling**: point, box (trilinear) and quadratic samplers, collocated and staggered, in index and world space | B0 | 0.5 k | low | `tools::BoxSampler`/`QuadraticSampler`/staggered variants through a C++ driver at random points | ε ≤ 2 ulp f32 (or bit-exact if the same operation order is kept, which is the aim) |
| **B3** | **Differential operators**: gradient (central, biased, WENO5), Laplacian, divergence, curl, mean curvature, \|∇φ\|, in index and world space | B2 | 1–1.5 k | low–medium (scheme details) | `vdb_tool -grad -div -curl -curvature`, `math/Operators.h` through a driver | ε per scheme; same active topology as the oracle |
| **B4** | **Statistics and LOD**: per-node min/max/average/σ, reduction to coarser levels (`MultiResGrid`-like) | B0 | 0.5 k | low | `vdb_tool -stats`, `vdb_lod` / `MultiResGrid` | statistics ε; coarser levels equal to the oracle's restriction (or a documented, different filter) |
| **B5** | **Filters and morphology**: dilate/erode active topology, mean/median/Gaussian, level set filters (offset, mean curvature flow, open/close) | B3 | 1–1.5 k | medium (narrow-band tracking interacts) | `vdb_tool -dilate -erode -open -close -gauss -mean -median`, `tools::Morphology` | topology bit-exact for morphology, values ε for filters |
| **B6** | **Resampling and transforms**: resample a grid into another transform, combine (min/max/sum/CSG union/intersection/difference), clip, prune with tolerance | B2, B0 | 1 k | low–medium | `vdb_tool -resample -transform -union -intersection -difference -clip -prune` | values ε; CSG bit-exact where the operation is min/max |
| **B7** | **Particles → level set**: rasterise spheres (position, radius, velocity trails), attribute transfer | B5 | 0.8 k | medium | `vdb_tool -points2ls`, `tools::ParticlesToLevelSet` | ε at the band; same band width and topology |
| **B8** | **Mesh ↔ level set**: mesh → SDF (sign, narrow band, unsigned option), SDF/fog → mesh (marching cubes or the dual method OpenVDB uses, adaptivity 0) | B3, B5 | 3–5 k (mesh → volume is the largest file in the library) | **high** (robust sign on non-manifold meshes; the dual method's details) | `vdb_tool -mesh2ls -ls2mesh` | mesh → SDF: values ε, same sign everywhere. SDF → mesh: same vertex count and positions ε for adaptivity 0, or Hausdorff distance ≤ 0.01 voxel when the method differs |
| **B9** | **Advection and re-distancing**: semi-Lagrangian volume advection (SEMI/MID/RK3/RK4/MacCormack/BFECC, limiters, staggered), level set advection (HJWENO5 + TVD-RK) with narrow-band tracking and re-initialisation, fast sweeping (fog↔SDF, field extension) | B3, B5 | 2–3 k | medium–high (tracking, stability, band rebuild) | `vdb_tool -enright` (the standard level set advection benchmark); `tools::VolumeAdvection`, `LevelSetAdvection`, `fogToSdf` through a driver | per step ε against the oracle. Enright test: volume loss and shape error within the oracle's own figures. Deterministic: same bytes native and wasm. |
| **B10** | **Poisson solver**: Laplacian matrix on the active voxels, Dirichlet/Neumann boundaries, PCG with Jacobi / incomplete Cholesky, on an **established sparse linear-algebra crate** (§7.5) if one fits; otherwise the reason it does not, and a reviewed decision before writing one | B0 (+ B3 for the boundary gradient) | 0.8–1.2 k of glue | medium (preconditioner quality, convergence on large domains) | `tools::poisson::solveWithBoundaryConditionsAndPreconditioner`; `vdb_tool` has no Poisson action, so a driver; "Remove Divergence" for the projection | residual below the oracle's tolerance; solution ε; divergence after projection ≤ the oracle's |
| **B11** | **Potential flow**: divergence-free wind around a collider level set (Laplace + Neumann) | B10, B5 | 0.4 k | low once B10 holds | `tools::PotentialFlow` through a driver | ε against the oracle |
| **B12** | **Solvers**: FLIP/PIC liquid, smoke, or shallow water, depending on the uses decided (§5.4) | B2–B11 | 4–8 k + validation | **high**: no bit-exact oracle | the physical validation bench of §5.4, and statistics against a reference simulator's export on the same scene | CPU reference deterministic across targets; every bench case within its stated tolerance; an optional GPU port measured against the CPU reference |

**Proposed order**, with the time axis (§9) inserted. The priority is what
unblocks the most later bricks and what tests best; the sequence follows
the dependencies.

| Rank | Brick | Why there |
|---|---|---|
| 1 | B0 values and grids | every brick needs it |
| 2 | B1 reader | gives every later brick real inputs and the bit-exact comparison with OpenVDB; the best-tested brick |
| 3 | B2 sampling | used by T3, B3, B6, B7 and B9; exact oracle |
| 4 | T1 shared arenas | changes the core's storage, so it is cheapest before more bricks build on the arenas (B4's per-node statistics will live in arenas too). It is judged by its own bench before anything else depends on it. |
| 5 | T2 versions and deltas | small; tests T1 from the outside |
| 6 | T3 sequences and `at(t)` | needs B2; it is the time axis's user-facing brick |
| 7 | T4 `.vdb` sequences | needs B1 and T3; the first real use of the sharing, measured on a real sequence |
| 8 | B1w writer | lets every later oracle run on files voxelle wrote (small, exact fixtures); round trips test B1 from the other side |
| 9 | B4 statistics and multi-resolution (OpenVDB's sense: per-node statistics, `MultiResGrid` levels) | small, exact oracle; needed by the GPU layout and ray skipping. Its arenas are T1's blocks from the start. |
| 10 | B3 differential operators | used by B5, B8, B9 and B10 |
| 11 | B6 resampling, CSG | depends only on B2; exact oracle for min/max operations |
| 12 | B5 filters and morphology | used by B7, B8, B9 and B11 |
| 13 | B9 advection, re-distancing, then T5 | B9 is used by T5 and B12, and the Enright benchmark is a standard oracle. T5 is small once B9 holds. |
| 14 | B7 particles → level set | needs B5; used by B12 |
| 15 | B10 Poisson | used by B11 and B12; starts with the `faer` wasm check |
| 16 | B11 potential flow | small once B10 holds |
| 17 | B8 mesh ↔ level set | highest risk, and fewer bricks depend on it (colliders for B12, meshing); can move earlier if a use needs meshes |
| 18 | B12 solvers | only once the uses are decided (§5.4) |

The GPU layout (§6) is an optional layer over B0 and B4. It can follow
rank 9 without waiting for the rest of the toolkit. Tiling and streaming
are not in this order (§11).

From B2 to B9, each brick's acceptance also includes the cut, apply and
glue test of §11.2.

**B0 and B1 are steps 2 and 3 of the plan and start now.** Nothing beyond
them starts before this order is agreed.

## 9. The time axis

OpenVDB has no time (§1.8): a simulation is one file per frame, and every
frame is a separate grid that shares nothing with its neighbours. voxelle
makes time a native dimension of a **whole grid**, independent of any
tiling. The time axis is a layer of its own, made of bricks T1–T5. It
reaches parity first (reading a sequence of `.vdb` files) and then goes
beyond OpenVDB: immutable versions, cheap snapshots, shared memory between
frames, deltas, and deterministic evaluation at any instant.

### 9.1 What it provides

- **Immutable versions of a grid.** `grid.snapshot()` returns a `Version`:
  an immutable, `Send + Sync` handle that is cheap to clone. The grid
  stays mutable. Writes after the snapshot never show through it.
- **Cheap snapshots through structural sharing.** A snapshot costs a
  number of pointer copies proportional to the arena *blocks* (§9.2), not
  to the voxels. Unchanged blocks stay shared between the grid and its
  versions, and between consecutive frames.
- **Deltas.** `diff(a, b)` returns the nodes, and through them the voxels,
  that differ between two versions. Shared blocks are skipped without
  being read, so the diff of two versions that differ by one leaf costs
  one block's worth of work plus one pointer comparison per block.
- **A sequence indexed by time.** Keyframes are versions at strictly
  increasing instants (`f64` seconds). Each keyframe has the same tree
  shape, background, class and transform. A transform that changes over
  time is the grid's metadata per keyframe, in a later step if a producer
  needs it.
- **Evaluation at any instant, deterministic, with no global state.**
  `seq.at(t)` returns a read-only view: the two neighbouring keyframes and
  a weight `w ∈ [0, 1]` computed in f64 from `t`. Before the first
  keyframe and after the last, the view clamps to the end keyframe. The
  view gives `get`, `probe`, an accessor and sampling (B2), and can be
  materialised into a grid.
  - **Interpolation, first form: linear.** For f32, f64 and Vec3, the
    value is `a + (b − a) · w`. The formula and its operation order are
    fixed, so the result is the same bit for bit on every target. A voxel
    is active at `t` if it is active in either keyframe; an inactive side
    contributes its own value, the background where it has none.
  - Other types (integers, bool, mask) take the nearest keyframe.
  - **Second form, once B9 exists: interpolation by advection.** The
    earlier keyframe is advected forward by `(t − t₀)` and the later one
    backward by `(t₁ − t)`, both in the velocity field (a `vel` grid of the
    sequence, or a field given by the caller). The two are then blended by
    `w`. Each is computed in closed form from its own keyframe, never
    accumulated from the previous instant. This is the form that keeps
    level sets free of the holes and ghosts linear blending makes (§5.2).
- **A `.vdb` sequence as a keyframe source.** Files are named with a frame
  number pattern and timed by a rate. Each file is read by B1 *into an
  edit of the previous frame* (§9.2, last point), so voxels that did not
  change share memory with the previous frame. A frame is read only when
  it is first needed.

### 9.2 What the core must have for this, without a rewrite

PR #1 was designed for it (`docs/00-design.md`, "Time and immutable
versions"). This is what is there, and what changes:

| Need | Today (PR #1) | Change (T1) |
|---|---|---|
| **Granularity of sharing** | Each level is one arena: flat `Vec`s of masks, values and child indices. | Each arena becomes **blocks of K nodes behind `Arc`**, K a power of two, fixed per level, and chosen by measurement. For leaves, 64 leaves of f32 is 128 KiB of values per block. A write first asks for exclusive access to its block, `Arc::make_mut`: a copy only if the block is shared, and only a reference-count check otherwise. |
| **Identity of a node** | A node is `(level, u32 index)`, never a pointer. | Unchanged, and it is what makes this work. A version and the grid it was taken from name the same node by the same index, so a diff compares blocks by `Arc::ptr_eq`, then nodes inside the differing blocks. The accessor caches indices, not pointers, so its cache stays valid when a block is copied on write. |
| **Cost of a clone** | A flat copy of every arena (`memcpy` of `Copy` data), proportional to the tree's size. | A copy of one `Arc` per block, plus the root map. The root map is small (one entry per 4096³ region) and is copied whole, or put behind an `Arc` if it ever shows in a measurement. |
| **Free lists** | One per level, inside the tree. | One per version. A version never reuses a node index that is still live in another version's shared block, because reuse writes into its own copy of the block. |
| **Writes that change nothing** | Already free on tiles: a write tested against a tile's state densifies nothing. | The same test before `make_mut` on a leaf. Setting a voxel to its current value then does not copy a shared block. A frame read as an edit of the previous one keeps the previous frame's blocks wherever its values are equal. |
| **Topology operations** (prune, clear) | Free nodes into the tree's free list. | Unchanged in their results. They act on the grid's own blocks (copied on write), never on a version. |

**The risk is the write path.** The design of PR #1 rejected `Arc`
subtrees because a copy-on-write check on every write descent costs the
insertion path. Blocks keep that cost to one reference-count read per
write when nothing is shared. T1 is accepted only with a bench of the write
and read paths, before and after, on the same machine: the bench against
OpenVDB (step 6) is brought forward for this brick. A
regression beyond a stated threshold sends the block size, or the
design, back for review.

### 9.3 The bricks of the time axis

| # | Brick | Depends on | Size | Risk | Oracle | Acceptance |
|---|---|---|---|---|---|---|
| **T1** | **Shared arenas**: blocks behind `Arc`, copy on write, per-version free lists, `snapshot()` | PR #1 | 0.6–1 k | **medium**: touches the core's hot paths | none in OpenVDB. A model: one `BTreeMap` per version, property-tested over random sequences of writes, snapshots, prunes and clears | PR #1's tests and its 13 mutants unchanged. Every version reads exactly its model, whatever is written afterwards. A snapshot costs O(blocks) (measured). Unchanged blocks are shared (`Arc::ptr_eq` counts). Write and read benches before/after within the agreed threshold. |
| **T2** | **Versions and deltas**: `Version`, `diff(a, b)`, memory accounting of shared versus owned bytes | T1 | 0.4–0.6 k | low | the model's diff | The diff equals the model's diff, voxel by voxel. Two identical versions diff in O(blocks) with no node read. The shared-bytes figure matches the blocks counted. |
| **T3** | **Sequences and `at(t)`**: keyframes, the view at `t`, linear interpolation for f32, f64 and Vec3, nearest for the others, clamping, materialisation | T2, B2 (sampling at a world point) | 0.6–0.8 k | low | closed forms: fields linear in time are reproduced exactly at every `t`; a per-voxel CPU reference of the formula | Bit-exact against the reference. Same bytes native and wasm (a wasm test of the formula in CI). No global state: views from many threads at once. |
| **T4** | **`.vdb` sequences as keyframes**: frame pattern and rate, lazy reading, each frame read as an edit of the previous | T3, B1 | 0.5–0.8 k | low–medium | the official reader, frame by frame (every frame bit-exact, as B1) | Every frame equal to B1 reading the same file alone. Memory of a CC0 animated sequence (§7.3) measured, shared and owned, against the sum of the frames read separately. |
| **T5** | **Interpolation by advection** | T3, B9 | 0.3–0.5 k | medium (it inherits B9's) | B9's oracle for each advection, through the driver; closed-form cases (a uniform velocity moves a field by exactly `u·Δt` when that is a whole number of voxels) | Bit-exact on the closed forms. Deterministic across targets. Each instant computed from its keyframes alone (tested: evaluating `t` after `t′` gives the same bytes as evaluating `t` first). |

### 9.4 Later, with tiles

When tiling comes (§11), the time axis is meant to apply per tile without
changing T1–T5. Each tile has its own versions, keyframes share instants
across tiles, and the diff of a tile is what a stream sends. Nothing of
that is designed here.

## 10. Risks that apply everywhere

- **No format specification.** The reader follows OpenVDB's sources as
  the specification. Reading them for the byte layout is fine: Apache-2.0,
  and a format is not code. Every brick is written from the format and the
  algorithms' published descriptions, never transcribed from OpenVDB's
  source. Where a literal port is ever unavoidable, it is
  marked with Apache-2.0 attribution and a `NOTICE` entry.
- **Malformed files.** OpenVDB 14 fixed out-of-bounds reads reported in its
  own point reader (`doc/changes.txt`, 14.0.0, "Security Fixes"). A web
  reader takes untrusted bytes. B1 bounds every allocation by the bytes
  actually present and is fuzzed.
- **Exactness against a moving reference.** The oracle image pins an
  OpenVDB version (14.0.0) by digest. Moving it is a reviewed change.
- **The bricks' size.** §8 is close to the library's own toolkit. The
  order puts first the bricks that unblock the most others, and each
  brick is useful on its own.

## 11. Later: tiling and integration

Tiling is a goal to keep in view, not the goal of the current work.

### 10.1 Out of the current order

These are neither designed nor estimated here. They are taken up when
tiling and volumetric 3D Tiles come up:

- a tile layer: a tree, an f64 origin and a local frame per tile;
- what the time axis (§9) does per tile (§9.4);
- tile formats, volumetric 3D Tiles, and streaming bricks in and out of
  the GPU layouts;
- compatibility with tuile.

### 10.2 What the current bricks must allow

This lists no design, only the constraints that keep tiling possible later
without rewriting B0–B12 or T1–T5. Each claim was checked against the core of PR #1
and the format.

| Requirement | Already guaranteed | Missing, and where it goes |
|---|---|---|
| **Cut and glue on exact index bounds.** A grid splits into pieces over boxes of integer indices and joins back bit-exactly. | The tree lives in `i32` index space, and node origins are powers of two. A box aligned on leaves (8) or lower nodes (128) moves whole nodes, with no voxel copy. Every piece of one grid has the same shape and background, which gluing needs. | No clip, copy or merge by box yet: this is B6, which must take half-open boxes (each voxel owned by exactly one piece). Pieces must share the background and the tree shape; B6 checks both. |
| **World transform in f64, shared by the pieces.** | B0 puts the maps in f64 (§1.3). | A piece must be described as *the grid's map plus an integer index offset*, never as a new f64 map re-derived per piece. Then pieces are exact relative to each other. B0's API exposes index offsets for this. This works for every map, the frustum included, because the offset is applied in index space before the map. |
| **Operators work on a region with a neighbourhood margin.** | Nothing yet (B2–B9 are not written). | Every operator declares its stencil radius:<br>• 1 for trilinear sampling and central differences;<br>• 3 for WENO5;<br>• the kernel width for filters;<br>• for advection, bounded by the maximum speed × Δt.<br>Each one reads from one region and writes another, so a piece plus its margin gives the same result as the whole grid. **Not true for every operator:** Poisson (B10) is global. Tiled, it needs a decomposition with repeated exchanges, not a fixed margin. B10 records that and keeps a whole-grid path. |
| **Per-node statistics computed by pieces and aggregated.** | Nothing yet (B4). | Store mergeable quantities, not results: min, max, count, sum, and sum of squares (or a pairwise moment merge) instead of a stored mean and σ. Merging follows tree order, so the result does not depend on how the grid was cut. A node wholly inside a piece gets the same statistics as in the whole grid. |
| **`.vdb` read and write by pieces.** | The format allows it. Grids carry their own byte offsets (§1.5, the header's grid-offsets flag in `Archive.cc`), so one grid can be read without the others. Each compressed buffer is prefixed by its byte count, and a negative count means stored raw (`Compression.cc`), so a buffer outside a box can be skipped without being decoded. OpenVDB itself reads a leaf's buffers clipped to a box (`LeafNode::readBuffers(is, bbox)`). | B1 reads from a byte source with seeks (a byte range, not a whole file in memory), and takes an optional box: topology is read whole, and buffers outside the box are skipped. The writer (B1w) writes any grid, so a piece can be written as a grid of its own; one file per piece or several grids per file are both valid `.vdb`. |
| **No global state; readable from many threads.** | Yes, in PR #1: no global state, `Tree: Send + Sync`, and many `Accessor`s on one `&Tree`, as tested by `a_tree_is_send_sync_and_readable_from_many_threads`. An accessor has its own cache, so there is one per thread, as in OpenVDB. Nodes are `u32` indices into arenas, so a piece's tree moves or clones as flat arrays. | Every brick keeps this: no global registry, no thread-local state, and determinism independent of the thread count. Each level arena of one piece is capped at 2³² nodes, which is far above a sensible piece size. |

**One test, added to each brick's acceptance from B2 to B9**, that makes
these requirements checkable: cut a grid into pieces, apply the operation
to each piece with its declared margin, glue the pieces back, and compare
with the operation on the whole grid. The result must be bit-exact.
