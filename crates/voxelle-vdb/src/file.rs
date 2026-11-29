// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! A `.vdb` file: its header, its metadata, the descriptors of its grids,
//! and the reading of one grid at a time.

use std::io::{Read, Seek};

use glam::{DVec3, IVec3, Vec3};
use half::f16;
use voxelle::{CoordBBox, Mask, Value};
use voxelle_grid::{Grid, GridClass, MetaValue, Metadata, Transform, VecType};

use crate::error::{Error, Result, corrupt};
use crate::meta;
use crate::source::Source;
use crate::tree::{self, LeafKind};
use crate::value::{Coding, FileValue};

const MAGIC: i64 = 0x5644_4220;
const HALF_SUFFIX: &str = "_HalfFloat";
/// Separates a grid's name from the index that makes it unique.
const SEP: char = '\u{1e}';

/// The file header.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Header {
    /// The file format version (222 to 225 are read).
    pub version: u32,
    /// The version of the library that wrote the file.
    pub library: (u32, u32),
    /// Whether the descriptors give each grid's position (files written
    /// with seeking; streams have none).
    pub grid_offsets: bool,
    /// The file's identifier, as written (36 characters).
    pub uuid: String,
}

/// What the file says of one grid before reading it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GridInfo {
    /// The name, unique within the file (a repeated name carries an index).
    pub unique_name: String,
    /// The name as given.
    pub name: String,
    /// The grid type, e.g. `Tree_float_5_4_3`, without the half suffix.
    pub grid_type: String,
    /// Whether floating-point values are stored as half floats.
    pub half: bool,
    /// The unique name of the grid whose tree this one shares, if any.
    pub instance_parent: Option<String>,
    grid_pos: u64,
    end_pos: u64,
}

/// A grid of any of the value types the format registers.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum AnyGrid {
    /// `Tree_float_5_4_3`.
    Float(Grid<f32>),
    /// `Tree_double_5_4_3`.
    Double(Grid<f64>),
    /// `Tree_half_5_4_3`.
    Half(Grid<f16>),
    /// `Tree_int32_5_4_3`.
    Int32(Grid<i32>),
    /// `Tree_int64_5_4_3`.
    Int64(Grid<i64>),
    /// `Tree_vec3s_5_4_3`.
    Vec3s(Grid<Vec3>),
    /// `Tree_vec3d_5_4_3`.
    Vec3d(Grid<DVec3>),
    /// `Tree_vec3i_5_4_3`.
    Vec3i(Grid<IVec3>),
    /// `Tree_bool_5_4_3`.
    Bool(Grid<bool>),
    /// `Tree_mask_5_4_3`.
    Mask(Grid<Mask>),
}

macro_rules! any_grid {
    ($self:ident, $g:ident => $e:expr) => {
        match $self {
            AnyGrid::Float($g) => $e,
            AnyGrid::Double($g) => $e,
            AnyGrid::Half($g) => $e,
            AnyGrid::Int32($g) => $e,
            AnyGrid::Int64($g) => $e,
            AnyGrid::Vec3s($g) => $e,
            AnyGrid::Vec3d($g) => $e,
            AnyGrid::Vec3i($g) => $e,
            AnyGrid::Bool($g) => $e,
            AnyGrid::Mask($g) => $e,
        }
    };
}

impl AnyGrid {
    /// The grid's name.
    pub fn name(&self) -> &str {
        any_grid!(self, g => &g.name)
    }

    /// The grid's class.
    pub fn class(&self) -> GridClass {
        any_grid!(self, g => g.class)
    }

    /// The grid's transform.
    pub fn transform(&self) -> &Transform {
        any_grid!(self, g => &g.transform)
    }

    /// The grid's other metadata.
    pub fn metadata(&self) -> &Metadata {
        any_grid!(self, g => &g.metadata)
    }

    /// The number of active voxels, tiles counted by their volume.
    pub fn active_voxel_count(&self) -> u64 {
        any_grid!(self, g => g.tree.active_voxel_count())
    }
}

/// How to read a grid.
#[derive(Clone, Debug, Default)]
pub struct ReadOptions {
    /// Keep only the voxels inside this index-space box: every voxel
    /// outside reads as the inactive background, and leaves entirely
    /// outside are skipped without being decoded.
    pub clip: Option<CoordBBox>,
}

/// An open `.vdb` file.
pub struct VdbFile<R> {
    src: Source<R>,
    header: Header,
    metadata: Metadata,
    grids: Vec<GridInfo>,
}

fn strip_index(unique: &str) -> &str {
    unique.split(SEP).next().unwrap_or(unique)
}

impl<R: Read + Seek> VdbFile<R> {
    /// Reads the header, the file metadata and the grid descriptors.
    pub fn open(reader: R) -> Result<Self> {
        let mut src = Source::new(reader)?;
        if src.remaining() < 8 || src.i64()? != MAGIC {
            return Err(Error::NotVdb);
        }
        let version = src.u32()?;
        if !(222..=225).contains(&version) {
            return Err(Error::UnsupportedVersion(version));
        }
        let library = (src.u32()?, src.u32()?);
        let grid_offsets = src.u8()? != 0;
        let uuid = String::from_utf8_lossy(&src.bytes(36)?).into_owned();
        let header = Header {
            version,
            library,
            grid_offsets,
            uuid,
        };
        let metadata = meta::metadata(&mut src)?;
        let count = src.i32()?;
        if count < 0 {
            return corrupt(format!("{count} grids"));
        }
        // A descriptor takes at least 36 bytes.
        src.need(count as u64 * 36)?;
        let mut grids = Vec::with_capacity(count as usize);
        for _ in 0..count {
            let unique_name = src.string()?;
            let mut grid_type = src.string()?;
            let half = grid_type.ends_with(HALF_SUFFIX);
            if half {
                grid_type.truncate(grid_type.len() - HALF_SUFFIX.len());
            }
            let parent = src.string()?;
            let (grid_pos, _block_pos, end_pos) = (src.i64()?, src.i64()?, src.i64()?);
            let mut info = GridInfo {
                name: strip_index(&unique_name).to_string(),
                unique_name,
                grid_type,
                half,
                instance_parent: (!parent.is_empty()).then_some(parent),
                grid_pos: 0,
                end_pos: 0,
            };
            if grid_offsets {
                if grid_pos < 0 || end_pos < grid_pos {
                    return corrupt(format!("grid {} at {grid_pos}..{end_pos}", info.unique_name));
                }
                info.grid_pos = grid_pos as u64;
                info.end_pos = end_pos as u64;
                src.seek_to(info.end_pos)?;
            } else {
                // A stream: the grid follows its descriptor; walk past it.
                info.grid_pos = src.pos();
                read_grid(&mut src, &info, None, true)?;
                info.end_pos = src.pos();
            }
            grids.push(info);
        }
        Ok(Self {
            src,
            header,
            metadata,
            grids,
        })
    }

    /// The header.
    pub fn header(&self) -> &Header {
        &self.header
    }

    /// The file's metadata.
    pub fn metadata(&self) -> &Metadata {
        &self.metadata
    }

    /// The grids' descriptors, in file order.
    pub fn grids(&self) -> &[GridInfo] {
        &self.grids
    }

    /// Reads grid `index`. An instance reads its parent's tree.
    pub fn read(&mut self, index: usize, options: &ReadOptions) -> Result<AnyGrid> {
        self.read_depth(index, options, 0)
    }

    fn read_depth(&mut self, index: usize, options: &ReadOptions, depth: usize) -> Result<AnyGrid> {
        let info = self
            .grids
            .get(index)
            .ok_or_else(|| Error::Corrupt(format!("no grid {index}")))?
            .clone();
        self.src.seek_to(info.grid_pos)?;
        let mut grid = read_grid(&mut self.src, &info, options.clip.as_ref(), false)?;
        if let Some(parent) = &info.instance_parent {
            let p = self
                .grids
                .iter()
                .position(|g| &g.unique_name == parent)
                .ok_or_else(|| Error::Corrupt(format!("instance of a missing grid {parent:?}")))?;
            if depth >= self.grids.len() {
                return corrupt("a cycle of instances");
            }
            let parent_grid = self.read_depth(p, options, depth + 1)?;
            share_tree(&mut grid, parent_grid)?;
        }
        Ok(grid)
    }

    /// Reads every grid, in file order.
    pub fn read_all(&mut self, options: &ReadOptions) -> Result<Vec<AnyGrid>> {
        (0..self.grids.len()).map(|i| self.read(i, options)).collect()
    }
}

fn share_tree(grid: &mut AnyGrid, parent: AnyGrid) -> Result<()> {
    macro_rules! share {
        ($($v:ident),*) => {
            match (grid, parent) {
                $((AnyGrid::$v(g), AnyGrid::$v(p)) => g.tree = p.tree,)*
                _ => return corrupt("an instance of a grid of another type"),
            }
        };
    }
    share!(Float, Double, Half, Int32, Int64, Vec3s, Vec3d, Vec3i, Bool, Mask);
    Ok(())
}

/// Moves the keys the grid model keeps as fields out of the metadata.
fn describe<V: Value>(
    info: &GridInfo,
    mut metadata: Metadata,
    transform: Transform,
    tree: voxelle::Tree<V>,
) -> Grid<V> {
    let mut take = |k: &str| match metadata.get(k) {
        Some(MetaValue::String(s)) => {
            let s = s.clone();
            metadata.remove(k);
            Some(s)
        }
        _ => None,
    };
    let name = take("name").unwrap_or_else(|| info.name.clone());
    let class = take("class").map_or(GridClass::Unknown, |s| GridClass::parse(&s));
    let vector_type = take("vector_type").map_or(VecType::Invariant, |s| VecType::parse(&s));
    // Delayed loading is gone from the reference library too, which drops
    // this key on read.
    metadata.remove("file_delayed_load");
    Grid {
        name,
        class,
        vector_type,
        transform,
        metadata,
        tree,
    }
}

/// What reading one grid's parts needs.
struct Ctx<'a> {
    info: &'a GridInfo,
    kind: LeafKind,
    coding: Coding,
    clip: Option<&'a CoordBBox>,
    scan: bool,
}

fn grid_of<S: FileValue, V: Value, R: Read + Seek>(
    src: &mut Source<R>,
    cx: &Ctx<'_>,
    conv: &dyn Fn(S) -> V,
) -> Result<Grid<V>> {
    let metadata = meta::metadata(src)?;
    let transform = Transform::new(meta::transform(src)?);
    let tree = if cx.info.instance_parent.is_some() {
        voxelle::Tree::new(conv(S::default()))
    } else {
        tree::read::<S, V, R>(src, cx.kind, cx.coding, cx.clip, cx.scan, conv)?
    };
    Ok(describe(cx.info, metadata, transform, tree))
}

/// Reads one grid at the source's position: compression flags, metadata,
/// transform, then (unless it is an instance) its tree.
fn read_grid<R: Read + Seek>(
    src: &mut Source<R>,
    info: &GridInfo,
    clip: Option<&CoordBBox>,
    scan: bool,
) -> Result<AnyGrid> {
    let compression = src.u32()?;
    let coding = Coding {
        compression,
        half: info.half,
    };
    let Some(value_type) = info
        .grid_type
        .strip_prefix("Tree_")
        .and_then(|t| t.strip_suffix("_5_4_3"))
    else {
        return Err(Error::Unsupported(format!("grid type {}", info.grid_type)));
    };
    let cx = |kind| Ctx {
        info,
        kind,
        coding,
        clip,
        scan,
    };
    let scalar = cx(LeafKind::Scalar);
    macro_rules! g {
        ($variant:ident, $s:ty) => {
            AnyGrid::$variant(grid_of::<$s, $s, R>(src, &scalar, &|v| v)?)
        };
    }
    Ok(match value_type {
        "float" => g!(Float, f32),
        "double" => g!(Double, f64),
        "half" => g!(Half, f16),
        "int32" => g!(Int32, i32),
        "int64" => g!(Int64, i64),
        "vec3s" => g!(Vec3s, Vec3),
        "vec3d" => g!(Vec3d, DVec3),
        "vec3i" => g!(Vec3i, IVec3),
        "bool" => AnyGrid::Bool(grid_of::<bool, bool, R>(src, &cx(LeafKind::Bool), &|v| v)?),
        "mask" => AnyGrid::Mask(grid_of::<bool, Mask, R>(src, &cx(LeafKind::Mask), &|_| Mask)?),
        other => return Err(Error::Unsupported(format!("grids of {other}"))),
    })
}
