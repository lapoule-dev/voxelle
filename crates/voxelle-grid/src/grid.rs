// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! A named grid: a tree with what says how to read it.

use voxelle::{Tree, Value};

use crate::{Metadata, Transform};

/// How a grid's values are to be read.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum GridClass {
    /// No stated class.
    #[default]
    Unknown,
    /// A narrow-band signed distance, negative inside; the background is
    /// the band's outer distance.
    LevelSet,
    /// A density: zero outside, positive inside.
    FogVolume,
    /// A vector grid whose components live on the cell faces (a MAC grid).
    Staggered,
}

impl GridClass {
    /// The string the format stores under the `class` key.
    pub fn as_str(self) -> &'static str {
        match self {
            GridClass::Unknown => "unknown",
            GridClass::LevelSet => "level set",
            GridClass::FogVolume => "fog volume",
            GridClass::Staggered => "staggered",
        }
    }

    /// The class a stored string names; any other string is `Unknown`, as
    /// the reference library reads it.
    pub fn parse(s: &str) -> Self {
        match s {
            "level set" => GridClass::LevelSet,
            "fog volume" => GridClass::FogVolume,
            "staggered" => GridClass::Staggered,
            _ => GridClass::Unknown,
        }
    }
}

/// How a vector grid's values transform with the grid.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum VecType {
    /// Not transformed (e.g. a colour).
    #[default]
    Invariant,
    /// Transformed like a gradient.
    Covariant,
    /// Transformed like a gradient, then normalised (e.g. a normal).
    CovariantNormalize,
    /// Transformed like a displacement (e.g. a velocity).
    ContravariantRelative,
    /// Transformed like a position.
    ContravariantAbsolute,
}

impl VecType {
    /// The string the format stores under the `vector_type` key.
    pub fn as_str(self) -> &'static str {
        match self {
            VecType::Invariant => "invariant",
            VecType::Covariant => "covariant",
            VecType::CovariantNormalize => "covariant normalize",
            VecType::ContravariantRelative => "contravariant relative",
            VecType::ContravariantAbsolute => "contravariant absolute",
        }
    }

    /// The vector type a stored string names; any other string is
    /// `Invariant`, as the reference library reads it.
    pub fn parse(s: &str) -> Self {
        match s {
            "covariant" => VecType::Covariant,
            "covariant normalize" => VecType::CovariantNormalize,
            "contravariant relative" => VecType::ContravariantRelative,
            "contravariant absolute" => VecType::ContravariantAbsolute,
            _ => VecType::Invariant,
        }
    }
}

/// A grid: a tree of `V`, its name, class, vector type, transform and the
/// rest of its metadata.
///
/// `name`, `class` and `vector_type` are fields of their own; `metadata`
/// holds every other key (the format keeps all of them as metadata, which
/// is how a reader and a writer map them).
#[derive(Clone, Debug)]
pub struct Grid<V: Value> {
    /// The grid's name (several grids of a file may share one).
    pub name: String,
    /// How the values are to be read.
    pub class: GridClass,
    /// How vector values transform (meaningful for vector grids).
    pub vector_type: VecType,
    /// The index-to-world map.
    pub transform: Transform,
    /// Every other metadata key.
    pub metadata: Metadata,
    /// The voxels.
    pub tree: Tree<V>,
}

impl<V: Value> Grid<V> {
    /// An empty grid named `name` whose voxels read `background`, with the
    /// identity transform, no class and no metadata.
    pub fn new(name: impl Into<String>, background: V) -> Self {
        Self {
            name: name.into(),
            class: GridClass::Unknown,
            vector_type: VecType::Invariant,
            transform: Transform::default(),
            metadata: Metadata::new(),
            tree: Tree::new(background),
        }
    }

    /// The same grid with `class`.
    pub fn with_class(mut self, class: GridClass) -> Self {
        self.class = class;
        self
    }

    /// The same grid with `transform`.
    pub fn with_transform(mut self, transform: Transform) -> Self {
        self.transform = transform;
        self
    }
}
