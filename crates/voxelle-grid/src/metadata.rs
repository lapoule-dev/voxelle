// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! Typed metadata: the key/value pairs a file and each grid carry.

use std::collections::BTreeMap;

use glam::{DMat4, DVec3, DVec4, IVec3, IVec4, Mat4, Vec3, Vec4};
use half::f16;

/// One metadata value, with the types the `.vdb` format registers.
///
/// A value of a type this crate does not know is kept as its type name and
/// raw bytes, so that it survives a read and a write unchanged.
#[derive(Clone, Debug, PartialEq)]
pub enum MetaValue {
    /// `bool`.
    Bool(bool),
    /// `int32`.
    Int32(i32),
    /// `int64`.
    Int64(i64),
    /// `half`.
    Half(f16),
    /// `float`.
    Float(f32),
    /// `double`.
    Double(f64),
    /// `string`.
    String(String),
    /// `vec2i`.
    Vec2i([i32; 2]),
    /// `vec2s`.
    Vec2s([f32; 2]),
    /// `vec2d`.
    Vec2d([f64; 2]),
    /// `vec3i`.
    Vec3i(IVec3),
    /// `vec3s`.
    Vec3s(Vec3),
    /// `vec3d`.
    Vec3d(DVec3),
    /// `vec4i`.
    Vec4i(IVec4),
    /// `vec4s`.
    Vec4s(Vec4),
    /// `vec4d`.
    Vec4d(DVec4),
    /// `mat4s`.
    Mat4s(Mat4),
    /// `mat4d`.
    Mat4d(DMat4),
    /// A type this crate does not know: its name and its bytes as stored.
    Unknown {
        /// The type name as stored.
        type_name: String,
        /// The value's bytes as stored.
        bytes: Vec<u8>,
    },
}

impl MetaValue {
    /// The type name the `.vdb` format stores for this value.
    pub fn type_name(&self) -> &str {
        match self {
            MetaValue::Bool(_) => "bool",
            MetaValue::Int32(_) => "int32",
            MetaValue::Int64(_) => "int64",
            MetaValue::Half(_) => "half",
            MetaValue::Float(_) => "float",
            MetaValue::Double(_) => "double",
            MetaValue::String(_) => "string",
            MetaValue::Vec2i(_) => "vec2i",
            MetaValue::Vec2s(_) => "vec2s",
            MetaValue::Vec2d(_) => "vec2d",
            MetaValue::Vec3i(_) => "vec3i",
            MetaValue::Vec3s(_) => "vec3s",
            MetaValue::Vec3d(_) => "vec3d",
            MetaValue::Vec4i(_) => "vec4i",
            MetaValue::Vec4s(_) => "vec4s",
            MetaValue::Vec4d(_) => "vec4d",
            MetaValue::Mat4s(_) => "mat4s",
            MetaValue::Mat4d(_) => "mat4d",
            MetaValue::Unknown { type_name, .. } => type_name,
        }
    }
}

/// A map of metadata, ordered by key (the order the format writes them in).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Metadata(BTreeMap<String, MetaValue>);

impl Metadata {
    /// No metadata.
    pub fn new() -> Self {
        Self::default()
    }

    /// The value under `key`.
    pub fn get(&self, key: &str) -> Option<&MetaValue> {
        self.0.get(key)
    }

    /// Sets `key` to `value`, returning the previous value.
    pub fn insert(&mut self, key: impl Into<String>, value: MetaValue) -> Option<MetaValue> {
        self.0.insert(key.into(), value)
    }

    /// Removes `key`, returning its value.
    pub fn remove(&mut self, key: &str) -> Option<MetaValue> {
        self.0.remove(key)
    }

    /// The pairs, ordered by key.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &MetaValue)> {
        self.0.iter().map(|(k, v)| (k.as_str(), v))
    }

    /// The number of pairs.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether there is no pair.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}
