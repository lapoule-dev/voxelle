// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! Named grids over a [`voxelle`] tree.
//!
//! A [`Grid`] is a tree with what says how to read it: a name, a
//! [`GridClass`] (level set, fog volume, staggered), a [`VecType`], an
//! index-to-world [`Transform`] in f64 and typed [`Metadata`]. This is the
//! model of the `.vdb` format, kept out of the tree core, which stays in
//! integer index space.
//!
//! ```
//! use voxelle::Coord;
//! use voxelle::glam::DVec3;
//! use voxelle_grid::{Grid, GridClass, Map, Transform};
//!
//! let mut g = Grid::new("density", 0.0f32)
//!     .with_class(GridClass::FogVolume)
//!     .with_transform(Transform::new(Map::uniform_scale_translate(0.5, DVec3::new(10.0, 0.0, 0.0))));
//! g.tree.set(Coord::new(2, 0, 0), 1.0);
//! assert_eq!(g.transform.voxel_to_world(Coord::new(2, 0, 0)), DVec3::new(11.0, 0.0, 0.0));
//! assert_eq!(g.class.as_str(), "fog volume");
//! ```

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod grid;
mod metadata;
mod transform;

pub use grid::{Grid, GridClass, VecType};
pub use metadata::{MetaValue, Metadata};
pub use transform::{Map, MapKind, Rows, Transform};
