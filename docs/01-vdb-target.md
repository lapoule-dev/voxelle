<!-- SPDX-License-Identifier: MIT OR Apache-2.0 -->
<!-- Copyright (c) lapoule.dev -->

# OpenVDB as the target: what it holds, what "simulating water with VDB" means, and the bricks

This study fixes what voxelle has to read, write and compute to live in the
OpenVDB ecosystem, and in what order. It answers two questions asked of
the project: can voxelle render the water and clouds that other tools
simulate, and should it run simulations of its own.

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

For voxelle, the map is the **local frame**. A tile's f64 origin and the
map together are the rebasing that tuile's rule asks for: f64 until the
switch to the local frame, then f32. The tree stays in integer index
space.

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

That is the gap voxelle is built for (`README.md`: "time as a native
dimension"). The time axis is the sequence. A frame is an immutable
version. Frames share structure where their trees are equal. Sub-frame
values come from advection by the velocity grid (§5).

### 1.9 NanoVDB

NanoVDB (in the same repository, Apache-2.0) is a read-only, pointer-free
linearisation of the same tree into one buffer, for GPUs. Each node holds
its min, max, average and standard deviation. Its FAQ lists CUDA, OpenCL, OpenGL, DX12,
OptiX, Vulkan, HLSL and GLSL, says WebGL support is in progress, and
describes a static topology. Those three points are *(unread)*: the FAQ
page refused automated fetches. No WebGPU/WGSL support is mentioned. It is
what voxelle's `compact()` layout (step 5) is modelled on. It is a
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
   - voxelle *produces* grids: advected sub-frames, resampled tiles, and
     later simulation output. Those must be readable by Blender, Houdini
     and renderers.
   - The writer is how test fixtures are made small and exact, instead of
     committing large third-party files.
   - Round trips (write → official `vdb_print`/Python reader → compare)
     test the reader from the other side.

   The writer comes after the reader, with zip and no compression first,
   then Blosc (LZ4 *compression* is in the same Rust crate).
3. **Model** grids as OpenVDB does: a named grid with a class, a vector
   type, a transform and metadata, over a tree. That model is the tile
   layer, not the tree core (step 2).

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
| Flow around an obstacle without simulating | `PotentialFlow.h` (Laplace's equation; "a global wind field around the collider") | useful for wind around terrain |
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
  variations. These are the animated test sequences for the time layer.
- Pure-Rust fluid solvers, for completeness (crates.io metadata read):
  - `salva3d` (Apache-2.0) is particle-based, SPH-style, not FLIP.
  - `blub` (MIT) is a wgpu FLIP/APIC experiment, not a library.
  - No mature pure-Rust FLIP crate was found.

## 5. Water: import, simulate, or both

Two different things are called "water" here, and they must not be
mixed:

- **Surface water**: sea, lakes, rivers seen on the globe. This is
  tuile's ground contract (water bodies, tuile-ground #176): a shader on a
  surface, waves as a procedural or spectral displacement. **No voxels.**
  voxelle is not involved, and nothing here changes that.
- **Volume water**: a splash, a wave breaking on a rock, a waterfall, a
  flooded street in a film shot. This is a level set (the liquid surface,
  `GRID_LEVEL_SET`), usually with a velocity grid (`vel`, often
  staggered), sometimes with foam, spray or whitewater as points or a fog
  grid. It is 3D, time-varying, and produced by a simulator.

### 5.1 Option A: voxelle imports and renders simulations made elsewhere

**What is needed**:

1. A `.vdb` reader.
2. Grids with class and transform.
3. A sequence as a time axis, with frames as immutable versions.
4. Trilinear and quadratic sampling, and the gradient (normal = ∇φ/|∇φ|).
5. Narrow-band-aware **sphere tracing** of the level set: march by φ
   itself, which is a distance. The empty space between nodes is skipped
   with the per-node min/max.
6. For sub-frame instants, one of two methods:
   - advect the frame-*n* level set by its velocity over Δt
     (semi-Lagrangian, as `VolumeAdvect`/`LevelSetAdvect` do);
   - blend the two neighbouring frames, each advected towards the
     instant: forward from *n*, backward from *n+1*.

   Linearly blending two level sets of different topology makes holes
   and ghosts. Blending after advection does not, to first order.
7. The GPU layouts, for real time.

Optionally, extract a mesh (marching cubes or dual contouring) for hosts
that want triangles.

- **Cost**: about the bricks B0–B5 and B8 of §8, and the time layer
  (step 4). These are needed anyway, for clouds and for any import.
- **Risk**: low. Every brick has an exact oracle (the official reader, the
  official samplers and `vdb_tool`), and the inputs are real files.
- **What it gives**: Houdini- or Blender-quality water in a voxelle scene,
  on every target. On the web, the sequence streams as tiles of frames.

### 5.2 Option B: voxelle runs its own simulation

A usable liquid solver is, in order:

1. particle seeding and reseeding;
2. P2G transfer;
3. gravity and forces;
4. boundary conditions against solids (from terrain, or meshes via
   mesh→level set);
5. pressure projection (PCG on the liquid's active voxels, free-surface
   Dirichlet condition, ghost-fluid treatment at the surface);
6. G2P transfer with the FLIP/PIC blend;
7. particle advection;
8. surface reconstruction (particles → level set, filter, re-distance);
9. time-step control (CFL);
10. viscosity and surface tension, if wanted.

Each piece rests on bricks B1–B11 of §8.

- **Cost**: large. The building blocks alone are the bulk of §8. The
  solver on top is months of work to reach the quality of the
  established solvers, mostly in tuning and validation, not in code.
- **Risk**: high. There is no bit-exact oracle for a simulator as a whole:
  two correct solvers diverge after a few steps. Validation is by physical
  tests (dam break, standing wave, volume conservation, Enright-like
  advection) and comparisons of statistics, not equality.
- **Where it would run**: on the CPU, the browser and a phone can afford
  small domains (a few 10⁵ active voxels) at interactive rates, at best.
  Real-time water at film quality is not available on a phone from any
  engine. The browser-scale options are a heightfield or shallow-water
  solver (2.5D) or a GPU compute solver, which WebGL2 does not have.
- **What it gives**: water reacting to a scene that was not known in
  advance (a track's terrain, a user's interaction). For a film shot,
  option A with a scene exported to a simulator gives more for less.

### 5.3 Recommendation

**Both, by stages, with A first and B as a decision taken later on
evidence.**

1. **A, now.** Reader, grids, sequences, sampling and gradient, sphere
   tracing, sub-frame advection, GPU layouts. This is the same path as
   clouds and any other imported volume. Nothing in it is speculative.
2. **The building blocks of B, in the order of §8.** Each brick has its own
   value even with no solver on top: mesh→level set to bring terrain or
   buildings in as colliders; filters; level set advection to animate an
   imported surface; Poisson to build divergence-free wind around terrain
   (`PotentialFlow`). Each one has an oracle in `vdb_tool` or the library.
3. **A solver (B) only when 1 and 2 are solid**, and only after one
   question is answered: which scene needs water that a simulator run
   offline cannot give? The answer decides what to build:
   - a FLIP/PIC liquid, CPU first, for a film or a desktop;
   - or a shallow-water/heightfield solver, for interactive water on
     every target.

   This study does not answer that question. It only shows that the bricks
   are the same either way.

## 6. Clouds

### 6.1 What a cloud volume is in VDB

A fog volume (`GRID_FOG_VOLUME`, f32, often written as half) of density,
or of water content scaled to a density. A simulated cloud has a `vel`
grid, and sometimes `temperature`. An **authored** cloud (a modelled
cumulus, the public production cloud data set of §7.2) is one static
density grid at several resolutions. A **simulated** cloud sequence is
one file per frame, like smoke.

### 6.2 How it fits tuile's cloud plan

tuile's study (`docs/explorations/volumetric-clouds.md`) puts its first
form in 2.5D: a weather map, profiles and noise, ray-marched (§3.2 there).
The voxel form comes later, as "a later form of the same field" (its §5.4
"volume form" and PR 8, "richer data"). That order stays. voxelle is not
needed for the analytic field and should not delay it. What voxelle gives
tuile's `CloudSource`, when the volume form comes:

| tuile needs | voxelle provides |
|---|---|
| a 3D density (or water content) field, tiled, streamed and evicted like tiles | a tile: a tree, an f64 origin and a local frame (step 4), with a `.vdb` reader for authored and simulated clouds |
| an hour axis with interpolation and advection by wind, deterministic (its §5.5) | the time layer: frames as immutable versions, sub-frame values by semi-Lagrangian advection in a velocity field. That field is the wind from the profiles, or the `vel` grid of a sequence, applied in closed form from the frame time with no frame-to-frame accumulation. Same inputs, same bytes on native and wasm. |
| empty-space skipping and LOD for the march | per-node min/max/average and the reduction (step 4), as NanoVDB keeps per node |
| GPU residency in the budget's "bricks" class (tuile's budget study, §3) | the two layouts of step 5. The linear buffer serves WebGPU and native. The atlas of 8³ bricks in a 3D texture plus an indirection texture serves WebGL2, which has `sampler3D` and no storage buffers. Both are a set of bricks of fixed size, which is what the budget's pool counts. |
| determinism, no GPU in the core, wasm | the core rules, unchanged |

### 6.3 Should voxelle simulate clouds

**No, not as such.** Clouds in tuile come from forecasts and observations
(the provider contract, §8 of tuile's study), and their motion is
advection by the forecast wind. That is brick B9 (volume advection) and
nothing more. A cloud microphysics or atmospheric solver is a weather
model; it is out of scope for an engine. Two bricks of §8 still help
clouds:

- `PotentialFlow`-style wind around terrain (B10, Poisson), to make
  orographic clouds hug relief;
- noise-driven detail at render time, which is tuile's medium, not
  voxelle.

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
time layer: one file per frame, changing topology, velocity grids.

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
| **B12** | **Liquid solver** (FLIP/PIC, or shallow water: §5.3 decides) | B2–B10 | 4–8 k + validation | **high**: no bit-exact oracle | physical tests (dam break, volume conservation, standing wave) and statistics against a reference simulator's export (Blender Mantaflow, a free producer, on the same scene) | to be written when §5.3's question is answered |

**Proposed order**, with the dependencies and the products that need them:

1. **B0 → B1 → B2 → B4**, then the time layer and GPU layouts (steps 4–5).
   This is option A and the clouds' volume form. **B0 and B1 are steps 2
   and 3 of the plan and start now.**
2. B3 → B1w → B6 (gradients for normals and sphere tracing; writing for
   round trips and exports).
3. B9 (sub-frame advection of imported sequences; cloud advection).
4. B5 → B7 → B8 (the level set toolkit; colliders from meshes and terrain).
5. B10 → B11 (projection; wind around terrain).
6. B12, only on the §5.3 decision.

Nothing beyond B0 and B1 starts before that order is agreed.

## 9. Risks that apply everywhere

- **No format specification.** The reader follows OpenVDB's sources as
  the specification. Reading them for the byte layout is fine: Apache-2.0,
  and a format is not code. Every brick is written from the format and the
  algorithms' published descriptions, never transcribed from OpenVDB's
  source (tuile's rule 4). Where a literal port is ever unavoidable, it is
  marked with Apache-2.0 attribution and a `NOTICE` entry.
- **Malformed files.** OpenVDB 14 fixed out-of-bounds reads reported in its
  own point reader (`doc/changes.txt`, 14.0.0, "Security Fixes"). A web
  reader takes untrusted bytes. B1 bounds every allocation by the bytes
  actually present and is fuzzed.
- **Exactness against a moving reference.** The oracle image pins an
  OpenVDB version (14.0.0) by digest. Moving it is a reviewed change.
- **The bricks' size.** §8 is close to the library's own toolkit. The
  order puts the parts every product needs first, and each brick can stop
  being worth it on its own.
