// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! A reader of the `.vdb` file format, in pure Rust.
//!
//! Reads files of format versions 222 to 225 (those written by OpenVDB 3
//! and later): file and grid metadata, the eight maps, and the trees of
//! every registered value type except point grids, with each compression
//! the format has (none, zip, Blosc with LZ4, active-mask compression) and
//! half floats. A tree is rebuilt with the nodes, tiles and inactive values
//! stored, so it reads exactly as the reference library reads the file.
//!
//! The source is any `Read + Seek`: [`VdbFile::open`] reads only the header,
//! the file metadata and the grid descriptors; [`VdbFile::read`] then seeks
//! to one grid. A clip box ([`ReadOptions::clip`]) keeps only the voxels
//! inside it, and skips the leaves outside without decoding them.
//!
//! Every count and size read from the file is checked against the file's
//! length before anything is allocated or read, so a damaged file gives an
//! [`Error`], never a panic or an unbounded allocation.
//!
//! ```no_run
//! use voxelle_vdb::{AnyGrid, ReadOptions, VdbFile};
//!
//! let mut file = VdbFile::open(std::fs::File::open("smoke.vdb")?)?;
//! for (i, g) in file.grids().to_vec().iter().enumerate() {
//!     println!("{} {}", g.name, g.grid_type);
//!     if let AnyGrid::Float(grid) = file.read(i, &ReadOptions::default())? {
//!         println!("{} active voxels", grid.tree.active_voxel_count());
//!     }
//! }
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod blosc;
mod error;
mod file;
mod meta;
mod source;
mod tree;
mod value;

pub use error::{Error, Result};
pub use file::{AnyGrid, GridInfo, Header, ReadOptions, VdbFile};
