// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! Index-to-world maps, in f64.
//!
//! The maps are those of the `.vdb` format: translation, scale, uniform
//! scale, scale-translate, uniform scale-translate, unitary, affine, and the
//! nonlinear frustum. A voxel's world position is the map applied to its
//! integer index, the voxel centre at the integer index.
//!
//! The forward maps evaluate the format's formulas in the format's order of
//! operations, so they give the reference library's bits (no fused
//! multiply-add: Rust never contracts, and the oracle is built without it).
//! The scale inverses multiply by the reciprocal, as the reference does. The
//! affine inverse uses `glam`'s 4×4 inverse, which differs from the
//! reference's algorithm in the last bits (see the tests for the bound).

use glam::{DMat4, DVec3, DVec4};
use voxelle::Coord;

/// A 4×4 matrix in the format's convention: row-major, applied to a row
/// vector (`v' = v · M`), translation in the last row.
pub type Rows = [[f64; 4]; 4];

/// What a map is: its kind and parameters, as the format stores them.
#[derive(Clone, Debug, PartialEq)]
pub enum MapKind {
    /// `w = i + t`.
    Translation {
        /// The translation.
        t: DVec3,
    },
    /// `w = i · s`, per axis.
    Scale {
        /// The scale per axis.
        s: DVec3,
    },
    /// `w = i · s`, one factor.
    UniformScale {
        /// The scale.
        s: f64,
    },
    /// `w = i · s + t`, per axis.
    ScaleTranslate {
        /// The scale per axis.
        s: DVec3,
        /// The translation.
        t: DVec3,
    },
    /// `w = i · s + t`, one factor: the usual voxel size and origin.
    UniformScaleTranslate {
        /// The scale.
        s: f64,
        /// The translation.
        t: DVec3,
    },
    /// A rotation, stored as an affine matrix.
    Unitary {
        /// The matrix, in the format's row convention.
        m: Rows,
    },
    /// `w = i · M`, any affine matrix.
    Affine {
        /// The matrix, in the format's row convention.
        m: Rows,
    },
    /// A frustum over an index box, tapered along z, then a linear map.
    NonlinearFrustum {
        /// The low corner of the index-space box the frustum spans.
        bbox_min: DVec3,
        /// The high corner of that box.
        bbox_max: DVec3,
        /// The ratio of the near face to the far face.
        taper: f64,
        /// The depth, in the units of the second map.
        depth: f64,
        /// The linear map applied after the frustum, in row convention.
        second: Rows,
    },
}

/// What a map precomputes for its inverse and the frustum's formula.
#[derive(Clone, Debug, PartialEq)]
enum Cache {
    None,
    Recip(DVec3),
    RecipUniform(f64),
    Inverse(Rows),
    Frustum {
        second_inv: Rows,
        lx: f64,
        xo: f64,
        yo: f64,
        gamma: f64,
        depth_on_lz: f64,
    },
}

/// An index-to-world map.
#[derive(Clone, Debug, PartialEq)]
pub struct Map {
    kind: MapKind,
    cache: Cache,
}

fn rows_from_glam(m: DMat4) -> Rows {
    // The format's row r is glam's column r: both hold the image of axis r.
    [
        m.x_axis.to_array(),
        m.y_axis.to_array(),
        m.z_axis.to_array(),
        m.w_axis.to_array(),
    ]
}

fn glam_from_rows(r: &Rows) -> DMat4 {
    DMat4::from_cols(
        DVec4::from_array(r[0]),
        DVec4::from_array(r[1]),
        DVec4::from_array(r[2]),
        DVec4::from_array(r[3]),
    )
}

fn invert(m: &Rows) -> Rows {
    rows_from_glam(glam_from_rows(m).inverse())
}

fn is_affine(m: &Rows) -> bool {
    m[0][3] == 0.0 && m[1][3] == 0.0 && m[2][3] == 0.0 && m[3][3] == 1.0
}

/// `v · M`, in the format's order of operations.
#[inline]
fn apply_rows(m: &Rows, v: DVec3) -> DVec3 {
    DVec3::new(
        v.x * m[0][0] + v.y * m[1][0] + v.z * m[2][0] + m[3][0],
        v.x * m[0][1] + v.y * m[1][1] + v.z * m[2][1] + m[3][1],
        v.x * m[0][2] + v.y * m[1][2] + v.z * m[2][2] + m[3][2],
    )
}

impl Map {
    /// A map of `kind`. `None` when it cannot be applied: a matrix that is
    /// not affine (last column not `(0, 0, 0, 1)`), or a frustum whose box
    /// is flat on an axis or whose taper or depth is zero.
    pub fn new(kind: MapKind) -> Option<Self> {
        let cache = match &kind {
            MapKind::Translation { .. } => Cache::None,
            MapKind::Scale { s } | MapKind::ScaleTranslate { s, .. } => Cache::Recip(1.0 / *s),
            MapKind::UniformScale { s } | MapKind::UniformScaleTranslate { s, .. } => {
                Cache::RecipUniform(1.0 / *s)
            }
            MapKind::Unitary { m } | MapKind::Affine { m } => {
                if !is_affine(m) {
                    return None;
                }
                Cache::Inverse(invert(m))
            }
            MapKind::NonlinearFrustum {
                bbox_min,
                bbox_max,
                taper,
                depth,
                second,
            } => {
                let e = *bbox_max - *bbox_min;
                if e.x == 0.0
                    || e.y == 0.0
                    || e.z == 0.0
                    || *taper == 0.0
                    || *depth == 0.0
                    || !is_affine(second)
                {
                    return None;
                }
                Cache::Frustum {
                    second_inv: invert(second),
                    lx: e.x,
                    xo: 0.5 * e.x,
                    yo: 0.5 * e.y,
                    gamma: (1.0 / taper - 1.0) / depth,
                    depth_on_lz: depth / e.z,
                }
            }
        };
        Some(Self { kind, cache })
    }

    /// The identity: a translation by zero.
    pub fn identity() -> Self {
        Self::translation(DVec3::ZERO)
    }

    /// `w = i + t`.
    pub fn translation(t: DVec3) -> Self {
        Self::new(MapKind::Translation { t }).expect("a translation always applies")
    }

    /// `w = i · s`.
    pub fn scale(s: DVec3) -> Self {
        Self::new(MapKind::Scale { s }).expect("a scale always applies")
    }

    /// `w = i · s`, one factor.
    pub fn uniform_scale(s: f64) -> Self {
        Self::new(MapKind::UniformScale { s }).expect("a scale always applies")
    }

    /// `w = i · s + t`.
    pub fn scale_translate(s: DVec3, t: DVec3) -> Self {
        Self::new(MapKind::ScaleTranslate { s, t }).expect("a scale always applies")
    }

    /// `w = i · s + t`, one factor: the usual voxel size and origin.
    pub fn uniform_scale_translate(s: f64, t: DVec3) -> Self {
        Self::new(MapKind::UniformScaleTranslate { s, t }).expect("a scale always applies")
    }

    /// An affine map, given as a `glam` matrix (column vectors); `None` when
    /// it is not affine.
    pub fn affine_glam(m: DMat4) -> Option<Self> {
        Self::new(MapKind::Affine { m: rows_from_glam(m) })
    }

    /// What the map is.
    pub fn kind(&self) -> &MapKind {
        &self.kind
    }

    /// The type name the `.vdb` format stores for this map.
    pub fn type_name(&self) -> &'static str {
        match self.kind {
            MapKind::Translation { .. } => "TranslationMap",
            MapKind::Scale { .. } => "ScaleMap",
            MapKind::UniformScale { .. } => "UniformScaleMap",
            MapKind::ScaleTranslate { .. } => "ScaleTranslateMap",
            MapKind::UniformScaleTranslate { .. } => "UniformScaleTranslateMap",
            MapKind::Unitary { .. } => "UnitaryMap",
            MapKind::Affine { .. } => "AffineMap",
            MapKind::NonlinearFrustum { .. } => "NonlinearFrustumMap",
        }
    }

    /// Whether the map is linear (every map but the frustum).
    pub fn is_linear(&self) -> bool {
        !matches!(self.kind, MapKind::NonlinearFrustum { .. })
    }

    /// The world position of index-space point `i`.
    pub fn index_to_world(&self, i: DVec3) -> DVec3 {
        match (&self.kind, &self.cache) {
            (MapKind::Translation { t }, _) => i + *t,
            (MapKind::Scale { s }, _) => i * *s,
            (MapKind::UniformScale { s }, _) => i * *s,
            (MapKind::ScaleTranslate { s, t }, _) => i * *s + *t,
            (MapKind::UniformScaleTranslate { s, t }, _) => i * *s + *t,
            (MapKind::Unitary { m } | MapKind::Affine { m }, _) => apply_rows(m, i),
            (
                MapKind::NonlinearFrustum { bbox_min, second, .. },
                Cache::Frustum {
                    lx,
                    xo,
                    yo,
                    gamma,
                    depth_on_lz,
                    ..
                },
            ) => {
                let mut o = i - *bbox_min;
                o.x -= xo;
                o.y -= yo;
                o.z *= depth_on_lz;
                let scale = (gamma * o.z + 1.0) / lx;
                o.x *= scale;
                o.y *= scale;
                apply_rows(second, o)
            }
            _ => unreachable!("a map's cache matches its kind"),
        }
    }

    /// The index-space point whose world position is `w`.
    pub fn world_to_index(&self, w: DVec3) -> DVec3 {
        match (&self.kind, &self.cache) {
            (MapKind::Translation { t }, _) => w - *t,
            (MapKind::Scale { .. }, Cache::Recip(r)) => w * *r,
            (MapKind::UniformScale { .. }, Cache::RecipUniform(r)) => w * *r,
            (MapKind::ScaleTranslate { t, .. }, Cache::Recip(r)) => (w - *t) * *r,
            (MapKind::UniformScaleTranslate { t, .. }, Cache::RecipUniform(r)) => (w - *t) * *r,
            (MapKind::Unitary { .. } | MapKind::Affine { .. }, Cache::Inverse(inv)) => apply_rows(inv, w),
            (
                MapKind::NonlinearFrustum { bbox_min, .. },
                Cache::Frustum {
                    second_inv,
                    lx,
                    xo,
                    yo,
                    gamma,
                    depth_on_lz,
                },
            ) => {
                let mut o = apply_rows(second_inv, w);
                let inv_scale = lx / (gamma * o.z + 1.0);
                o.x *= inv_scale;
                o.y *= inv_scale;
                o.x += xo;
                o.y += yo;
                o.z /= depth_on_lz;
                o + *bbox_min
            }
            _ => unreachable!("a map's cache matches its kind"),
        }
    }
}

/// The transform of a grid: its index-to-world map.
#[derive(Clone, Debug, PartialEq)]
pub struct Transform {
    map: Map,
}

impl Default for Transform {
    fn default() -> Self {
        Self { map: Map::identity() }
    }
}

impl Transform {
    /// A transform made of `map`.
    pub fn new(map: Map) -> Self {
        Self { map }
    }

    /// The map.
    pub fn map(&self) -> &Map {
        &self.map
    }

    /// The world position of index-space point `i`.
    pub fn index_to_world(&self, i: DVec3) -> DVec3 {
        self.map.index_to_world(i)
    }

    /// The world position of the centre of voxel `c`.
    pub fn voxel_to_world(&self, c: Coord) -> DVec3 {
        self.map.index_to_world(coord_f64(c))
    }

    /// The world position of point `i` of a piece whose index space starts
    /// at `offset` in this grid's: `map(i + offset)`. A piece of a grid is
    /// described by the grid's map and an integer offset, never by a map of
    /// its own, so pieces stay exact relative to each other.
    pub fn index_to_world_offset(&self, i: DVec3, offset: Coord) -> DVec3 {
        self.map.index_to_world(i + coord_f64(offset))
    }

    /// The index-space point whose world position is `w`.
    pub fn world_to_index(&self, w: DVec3) -> DVec3 {
        self.map.world_to_index(w)
    }
}

fn coord_f64(c: Coord) -> DVec3 {
    DVec3::new(f64::from(c.x), f64::from(c.y), f64::from(c.z))
}
