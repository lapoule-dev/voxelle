// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The reader against the reference library.
//!
//! `tests/data/*.vdb.gz` were written by `oracle/vdb.cpp` with OpenVDB (the
//! commit in `tests/oracle/oracle.txt`, built by `docker/Dockerfile.oracle`),
//! and gzipped. `tests/oracle/vdb.txt` is what the same library read back:
//! the header, every metadata item's bytes, each map's parameters, and for
//! each tree a digest of its exact structure (every root entry, every
//! node's tiles with their values and states, every leaf's mask and 512
//! values), its active voxel count and leaf count; for clipped reads, a
//! digest of every voxel of a region around the box. This test reads the
//! same files and computes the same things.

use std::collections::BTreeMap;
use std::io::{Cursor, Read};

use voxelle::glam::{DMat4, DVec3, IVec3, Vec3};
use voxelle::half::f16;
use voxelle::{Coord, CoordBBox, Mask, NodeVisitor, Tree, Value};
use voxelle_grid::{Grid, MapKind, MetaValue};
use voxelle_vdb::{AnyGrid, ReadOptions, VdbFile};

const ORACLE: &str = include_str!("oracle/vdb.txt");

pub fn fixture(name: &str) -> Vec<u8> {
    let gz = std::fs::read(format!("{}/tests/data/{name}.gz", env!("CARGO_MANIFEST_DIR"))).expect("fixture");
    let mut out = Vec::new();
    flate2::read::GzDecoder::new(&gz[..])
        .read_to_end(&mut out)
        .expect("gzip");
    out
}

fn unhex(s: &str) -> Vec<u8> {
    if s == "-" {
        return Vec::new();
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).expect("hex"))
        .collect()
}

fn hexd(s: &str) -> u64 {
    u64::from_str_radix(s, 16).expect("hex")
}

// ---- the digest ------------------------------------------------------------

struct Fnv(u64);

impl Fnv {
    fn new() -> Self {
        Fnv(0xcbf2_9ce4_8422_2325)
    }
    fn bytes(&mut self, b: &[u8]) {
        for &x in b {
            self.0 ^= u64::from(x);
            self.0 = self.0.wrapping_mul(0x0100_0000_01b3);
        }
    }
    fn u8(&mut self, v: u8) {
        self.bytes(&[v]);
    }
    fn u32(&mut self, v: u32) {
        self.bytes(&v.to_le_bytes());
    }
    fn coord(&mut self, c: Coord) {
        for v in [c.x, c.y, c.z] {
            self.bytes(&v.to_le_bytes());
        }
    }
}

/// A value's bytes in the digest: as stored in memory, little-endian.
trait Canon: Value {
    fn put(&self, f: &mut Fnv);
}

macro_rules! canon_le {
    ($($t:ty),*) => {$(
        impl Canon for $t {
            fn put(&self, f: &mut Fnv) {
                f.bytes(&self.to_le_bytes());
            }
        }
    )*};
}
canon_le!(f32, f64, i32, i64, f16);

impl Canon for bool {
    fn put(&self, f: &mut Fnv) {
        f.u8(u8::from(*self));
    }
}
impl Canon for Vec3 {
    fn put(&self, f: &mut Fnv) {
        self.to_array().iter().for_each(|v| v.put(f));
    }
}
impl Canon for DVec3 {
    fn put(&self, f: &mut Fnv) {
        self.to_array().iter().for_each(|v| v.put(f));
    }
}
impl Canon for IVec3 {
    fn put(&self, f: &mut Fnv) {
        self.to_array().iter().for_each(|v| v.put(f));
    }
}
impl Canon for Mask {
    fn put(&self, _: &mut Fnv) {}
}

struct Structure(Fnv);

impl<V: Canon> NodeVisitor<V> for Structure {
    fn root_tile(&mut self, origin: Coord, value: V, active: bool) {
        self.0.u8(b'R');
        self.0.coord(origin);
        value.put(&mut self.0);
        self.0.u8(u8::from(active));
    }
    fn upper(&mut self, origin: Coord) {
        self.0.u8(b'U');
        self.0.coord(origin);
    }
    fn lower(&mut self, slot: usize, _origin: Coord) {
        self.0.u8(b'L');
        self.0.u32(slot as u32);
    }
    fn tile(&mut self, level: u32, slot: usize, value: V, active: bool) {
        self.0.u8(if level == 2 { b'T' } else { b't' });
        self.0.u32(slot as u32);
        value.put(&mut self.0);
        self.0.u8(u8::from(active));
    }
    fn leaf(&mut self, slot: usize, _origin: Coord, mask: &[u64], value: &dyn Fn(usize) -> V) {
        self.0.u8(b'F');
        self.0.u32(slot as u32);
        for w in mask {
            self.0.bytes(&w.to_le_bytes());
        }
        for i in 0..512 {
            value(i).put(&mut self.0);
        }
    }
}

fn structure<V: Canon>(t: &Tree<V>) -> u64 {
    let mut s = Structure(Fnv::new());
    s.0.u8(b'B');
    t.background().put(&mut s.0);
    t.visit(&mut s);
    s.0.0
}

fn region<V: Canon>(t: &Tree<V>, r: CoordBBox) -> u64 {
    let mut f = Fnv::new();
    let mut acc = t.accessor();
    for c in r.coords() {
        let (v, a) = acc.probe(c);
        v.put(&mut f);
        f.u8(u8::from(a));
    }
    f.0
}

macro_rules! with_grid {
    ($g:expr, $t:ident => $e:expr) => {
        match $g {
            AnyGrid::Float($t) => $e,
            AnyGrid::Double($t) => $e,
            AnyGrid::Half($t) => $e,
            AnyGrid::Int32($t) => $e,
            AnyGrid::Int64($t) => $e,
            AnyGrid::Vec3s($t) => $e,
            AnyGrid::Vec3d($t) => $e,
            AnyGrid::Vec3i($t) => $e,
            AnyGrid::Bool($t) => $e,
            AnyGrid::Mask($t) => $e,
            _ => unreachable!("every grid type"),
        }
    };
}

fn grid_type(g: &AnyGrid) -> &'static str {
    match g {
        AnyGrid::Float(_) => "Tree_float_5_4_3",
        AnyGrid::Double(_) => "Tree_double_5_4_3",
        AnyGrid::Half(_) => "Tree_half_5_4_3",
        AnyGrid::Int32(_) => "Tree_int32_5_4_3",
        AnyGrid::Int64(_) => "Tree_int64_5_4_3",
        AnyGrid::Vec3s(_) => "Tree_vec3s_5_4_3",
        AnyGrid::Vec3d(_) => "Tree_vec3d_5_4_3",
        AnyGrid::Vec3i(_) => "Tree_vec3i_5_4_3",
        AnyGrid::Bool(_) => "Tree_bool_5_4_3",
        AnyGrid::Mask(_) => "Tree_mask_5_4_3",
        _ => unreachable!("every grid type"),
    }
}

// ---- metadata and maps as the format stores them ---------------------------

fn meta_bytes(v: &MetaValue) -> Vec<u8> {
    fn cat<const N: usize, T: Copy>(a: [T; N], f: impl Fn(T) -> Vec<u8>) -> Vec<u8> {
        a.into_iter().flat_map(f).collect()
    }
    let f32b = |x: f32| x.to_le_bytes().to_vec();
    let f64b = |x: f64| x.to_le_bytes().to_vec();
    let i32b = |x: i32| x.to_le_bytes().to_vec();
    match v {
        MetaValue::Bool(b) => vec![u8::from(*b)],
        MetaValue::Int32(x) => x.to_le_bytes().to_vec(),
        MetaValue::Int64(x) => x.to_le_bytes().to_vec(),
        MetaValue::Half(x) => x.to_le_bytes().to_vec(),
        MetaValue::Float(x) => x.to_le_bytes().to_vec(),
        MetaValue::Double(x) => x.to_le_bytes().to_vec(),
        MetaValue::String(s) => s.as_bytes().to_vec(),
        MetaValue::Vec2i(a) => cat(*a, i32b),
        MetaValue::Vec2s(a) => cat(*a, f32b),
        MetaValue::Vec2d(a) => cat(*a, f64b),
        MetaValue::Vec3i(a) => cat(a.to_array(), i32b),
        MetaValue::Vec3s(a) => cat(a.to_array(), f32b),
        MetaValue::Vec3d(a) => cat(a.to_array(), f64b),
        MetaValue::Vec4i(a) => cat(a.to_array(), i32b),
        MetaValue::Vec4s(a) => cat(a.to_array(), f32b),
        MetaValue::Vec4d(a) => cat(a.to_array(), f64b),
        MetaValue::Mat4s(m) => cat(m.to_cols_array(), f32b),
        MetaValue::Mat4d(m) => cat(m.to_cols_array(), f64b),
        MetaValue::Unknown { bytes, .. } => bytes.clone(),
    }
}

fn map_params(k: &MapKind) -> Vec<u64> {
    let v3 = |v: DVec3| v.to_array().map(f64::to_bits).to_vec();
    let rows = |m: &[[f64; 4]; 4]| m.iter().flatten().map(|x| x.to_bits()).collect::<Vec<_>>();
    match k {
        MapKind::Translation { t } => v3(*t),
        MapKind::Scale { s } => v3(*s),
        MapKind::UniformScale { s } => vec![s.to_bits()],
        MapKind::ScaleTranslate { s, t } => [v3(*s), v3(*t)].concat(),
        MapKind::UniformScaleTranslate { s, t } => [vec![s.to_bits()], v3(*t)].concat(),
        MapKind::Unitary { m } | MapKind::Affine { m } => rows(m),
        MapKind::NonlinearFrustum {
            bbox_min,
            bbox_max,
            taper,
            depth,
            second,
        } => [
            v3(*bbox_min),
            v3(*bbox_max),
            vec![taper.to_bits(), depth.to_bits()],
            rows(second),
        ]
        .concat(),
    }
}

/// "name" or "name[n]", as the reference library prints a unique name.
fn printed(unique: &str) -> String {
    match unique.split_once('\u{1e}') {
        Some((n, i)) => format!("{n}[{i}]"),
        None => unique.to_string(),
    }
}

// ---- the comparison --------------------------------------------------------

#[derive(Default)]
struct OracleFile {
    header: Vec<String>,
    fmeta: Vec<(String, String, Vec<u8>)>,
    grids: Vec<OracleGrid>,
    clips: Vec<Vec<String>>,
}

#[derive(Default)]
struct OracleGrid {
    name: String,
    grid_type: String,
    meta: Vec<(String, String, Vec<u8>)>,
    xform: Vec<String>,
    tree: Vec<String>,
}

fn s(hex: &str) -> String {
    String::from_utf8(unhex(hex)).expect("utf-8")
}

fn oracle() -> BTreeMap<String, OracleFile> {
    let mut files: BTreeMap<String, OracleFile> = BTreeMap::new();
    let mut cur = String::new();
    for line in ORACLE.lines() {
        let w: Vec<String> = line.split_whitespace().map(String::from).collect();
        match w[0].as_str() {
            "file" => {
                cur = w[1].clone();
                files.entry(cur.clone()).or_default().header = w;
            }
            "fmeta" => files
                .get_mut(&cur)
                .unwrap()
                .fmeta
                .push((s(&w[2]), s(&w[3]), unhex(&w[4]))),
            "grid" => files.get_mut(&cur).unwrap().grids.push(OracleGrid {
                name: s(&w[2]),
                grid_type: w[3].clone(),
                ..Default::default()
            }),
            "gmeta" => {
                let g = files.get_mut(&cur).unwrap().grids.last_mut().unwrap();
                g.meta.push((s(&w[2]), s(&w[3]), unhex(&w[4])));
            }
            "xform" => files.get_mut(&cur).unwrap().grids.last_mut().unwrap().xform = w,
            "tree" => files.get_mut(&cur).unwrap().grids.last_mut().unwrap().tree = w,
            "clip" => files.get_mut(&w[1]).unwrap().clips.push(w),
            other => panic!("unknown oracle line {other}"),
        }
    }
    files
}

fn check_meta(what: &str, oracle: &[(String, String, Vec<u8>)], ours: &voxelle_grid::Metadata) {
    for (k, t, b) in oracle {
        let v = ours.get(k).unwrap_or_else(|| panic!("{what}: no {k}"));
        assert_eq!(v.type_name(), t, "{what}: type of {k}");
        assert_eq!(&meta_bytes(v), b, "{what}: bytes of {k}");
    }
    assert_eq!(ours.len(), oracle.len(), "{what}: metadata count");
}

fn check_grid<V: Canon>(what: &str, o: &OracleGrid, g: &Grid<V>) {
    // The fields the grid model takes out of the metadata.
    let mut rest = Vec::new();
    let mut seen = (false, false);
    for (k, t, b) in &o.meta {
        match k.as_str() {
            "name" => assert_eq!(g.name.as_bytes(), &b[..], "{what}: name"),
            "class" => {
                seen.0 = true;
                assert_eq!(g.class.as_str().as_bytes(), &b[..], "{what}: class")
            }
            "vector_type" => {
                seen.1 = true;
                assert_eq!(g.vector_type.as_str().as_bytes(), &b[..], "{what}: vector type")
            }
            _ => rest.push((k.clone(), t.clone(), b.clone())),
        }
    }
    if !seen.0 {
        assert_eq!(g.class, voxelle_grid::GridClass::Unknown, "{what}: class");
    }
    if !seen.1 {
        assert_eq!(
            g.vector_type,
            voxelle_grid::VecType::Invariant,
            "{what}: vector type"
        );
    }
    check_meta(what, &rest, &g.metadata);

    let map = g.transform.map();
    assert_eq!(map.type_name(), o.xform[2], "{what}: map type");
    let want: Vec<u64> = o.xform[3..].iter().map(|x| hexd(x)).collect();
    assert_eq!(map_params(map.kind()), want, "{what}: map parameters");

    assert_eq!(
        format!("{:016x}", structure(&g.tree)),
        o.tree[3],
        "{what}: structure"
    );
    assert_eq!(
        g.tree.active_voxel_count().to_string(),
        o.tree[5],
        "{what}: active voxels"
    );
    assert_eq!(g.tree.stats().leaf_nodes.to_string(), o.tree[7], "{what}: leaves");
}

#[test]
fn every_fixture_reads_as_the_reference_reads_it() {
    let files = oracle();
    assert!(files.len() >= 15, "the oracle lists the fixtures");
    let (mut grids, mut clips) = (0, 0);
    for (name, o) in &files {
        let bytes = fixture(name);
        let mut f = VdbFile::open(Cursor::new(bytes)).unwrap_or_else(|e| panic!("{name}: {e}"));
        let h = f.header();
        assert_eq!(h.version.to_string(), o.header[3], "{name}: version");
        assert_eq!(
            format!("{} {}", h.library.0, h.library.1),
            format!("{} {}", o.header[5], o.header[6])
        );
        assert_eq!(h.grid_offsets, o.header[8] == "1", "{name}: offsets");
        assert_eq!(h.uuid, o.header[10], "{name}: uuid");
        check_meta(&format!("{name} file"), &o.fmeta, f.metadata());

        assert_eq!(f.grids().len(), o.grids.len(), "{name}: grid count");
        for og in &o.grids {
            let what = format!("{name} {}", og.name);
            let i = f
                .grids()
                .iter()
                .position(|g| printed(&g.unique_name) == og.name)
                .unwrap_or_else(|| panic!("{what}: not found"));
            let g = f
                .read(i, &ReadOptions::default())
                .unwrap_or_else(|e| panic!("{what}: {e}"));
            assert_eq!(grid_type(&g), og.grid_type, "{what}: type");
            with_grid!(&g, t => check_grid(&what, og, t));
            grids += 1;
        }

        for c in &o.clips {
            let grid = s(&c[2]);
            let n: Vec<i32> = c[3..9].iter().map(|x| x.parse().unwrap()).collect();
            let r: Vec<i32> = c[10..16].iter().map(|x| x.parse().unwrap()).collect();
            let clip = CoordBBox::new(Coord::new(n[0], n[1], n[2]), Coord::new(n[3], n[4], n[5]));
            let reg = CoordBBox::new(Coord::new(r[0], r[1], r[2]), Coord::new(r[3], r[4], r[5]));
            let what = format!("{name} {grid} clipped to {clip:?}");
            let i = f
                .grids()
                .iter()
                .position(|g| printed(&g.unique_name) == grid)
                .expect("clip grid");
            let g = f
                .read(i, &ReadOptions { clip: Some(clip) })
                .unwrap_or_else(|e| panic!("{what}: {e}"));
            let (hash, active) = with_grid!(&g, t => (region(&t.tree, reg), t.tree.active_voxel_count()));
            assert_eq!(format!("{hash:016x}"), c[17], "{what}: region");
            assert_eq!(active.to_string(), c[19], "{what}: active voxels");
            clips += 1;
        }
    }
    println!("{grids} grids and {clips} clipped reads checked against the reference");
    assert!(grids >= 60 && clips >= 50, "{grids} grids, {clips} clips");
}

#[test]
fn an_instance_shares_its_parents_tree_and_keeps_its_own_transform() {
    let mut f = VdbFile::open(Cursor::new(fixture("instance.vdb"))).unwrap();
    let b = f.grids().iter().position(|g| g.name == "b").unwrap();
    assert!(f.grids()[b].instance_parent.is_some());
    let (AnyGrid::Float(a), AnyGrid::Float(bg)) = (
        f.read(1 - b, &ReadOptions::default()).unwrap(),
        f.read(b, &ReadOptions::default()).unwrap(),
    ) else {
        panic!("float grids")
    };
    assert_eq!(structure(&a.tree), structure(&bg.tree));
    assert_ne!(a.transform, bg.transform);
}

/// Counts the bytes a reader hands out.
struct Counting<R> {
    inner: R,
    read: std::rc::Rc<std::cell::Cell<u64>>,
}
impl<R: Read> Read for Counting<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.read.set(self.read.get() + n as u64);
        Ok(n)
    }
}
impl<R: std::io::Seek> std::io::Seek for Counting<R> {
    fn seek(&mut self, p: std::io::SeekFrom) -> std::io::Result<u64> {
        self.inner.seek(p)
    }
}

#[test]
fn a_clipped_read_skips_the_leaves_outside_without_reading_them() {
    let counter = std::rc::Rc::new(std::cell::Cell::new(0));
    let src = Counting {
        inner: Cursor::new(fixture("levelset_blosc_mask.vdb")),
        read: counter.clone(),
    };
    let mut f = VdbFile::open(src).unwrap();
    let i = f.grids().iter().position(|g| g.name == "sphere").unwrap();
    let before = counter.get();
    let full = f.read(i, &ReadOptions::default()).unwrap();
    let whole = counter.get() - before;
    let mut clipped = |b: CoordBBox| {
        let before = counter.get();
        let g = f.read(i, &ReadOptions { clip: Some(b) }).unwrap();
        (g, counter.get() - before)
    };
    // The topology (the masks of the sphere's 8 upper nodes, about 64 KB)
    // is read whatever the box, as the reference reads it; the leaf
    // buffers, about 20 KB here, are read only for the leaves the box
    // touches.
    let (_, everything) = clipped(CoordBBox::new(Coord::new(-50, -50, -50), Coord::new(50, 50, 50)));
    assert_eq!(everything, whole, "a box around every leaf reads every leaf");
    let (part, small) = clipped(CoordBBox::new(Coord::new(10, 0, 0), Coord::new(14, 4, 4)));
    assert!(
        small + 15_000 < whole,
        "a box touching one leaf reads {small} of {whole} bytes"
    );
    assert!(part.active_voxel_count() < full.active_voxel_count());
    let AnyGrid::Float(p) = part else { panic!("float") };
    let outside = Coord::new(-10, 0, 0);
    assert_eq!(p.tree.probe(outside), (p.tree.background(), false));
}

#[test]
fn unknown_and_temporary_metadata_are_kept_and_dropped_as_the_reference_does() {
    let f = VdbFile::open(Cursor::new(fixture("maps.vdb"))).unwrap();
    assert_eq!(
        f.metadata().get("m_unknown"),
        Some(&MetaValue::Unknown {
            type_name: "custom_type".into(),
            bytes: vec![1, 2, 3, 4, 5]
        })
    );
    assert!(f.metadata().get("m_temporary").is_none());
    assert!(
        matches!(f.metadata().get("m_mat4d"), Some(MetaValue::Mat4d(m)) if m.x_axis.x == 0.9 && m.w_axis.z == 1000.125)
    );
    let _ = DMat4::IDENTITY;
}
