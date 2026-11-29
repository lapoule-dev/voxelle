// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! Metadata maps and transforms, as stored.

use std::io::{Read, Seek};

use glam::{DMat4, DVec3, DVec4, IVec3, IVec4, Mat4, Vec3, Vec4};
use half::f16;
use voxelle_grid::{Map, MapKind, MetaValue, Metadata, Rows};

use crate::error::{Error, Result, corrupt};
use crate::source::Source;

fn f32s<const N: usize>(b: &[u8]) -> [f32; N] {
    core::array::from_fn(|i| f32::from_le_bytes(b[4 * i..4 * i + 4].try_into().expect("4 bytes")))
}
fn f64s<const N: usize>(b: &[u8]) -> [f64; N] {
    core::array::from_fn(|i| f64::from_le_bytes(b[8 * i..8 * i + 8].try_into().expect("8 bytes")))
}
fn i32s<const N: usize>(b: &[u8]) -> [i32; N] {
    core::array::from_fn(|i| i32::from_le_bytes(b[4 * i..4 * i + 4].try_into().expect("4 bytes")))
}

/// The byte size of a registered metadata type, `None` for a string or an
/// unregistered type.
fn fixed_size(type_name: &str) -> Option<usize> {
    Some(match type_name {
        "bool" => 1,
        "half" => 2,
        "float" | "int32" | "ptidx32" => 4,
        "double" | "int64" | "ptidx64" => 8,
        "vec2i" | "vec2s" => 8,
        "vec2d" => 16,
        "vec3i" | "vec3s" => 12,
        "vec3d" => 24,
        "vec4i" | "vec4s" => 16,
        "vec4d" => 32,
        "mat4s" => 64,
        "mat4d" => 128,
        _ => return None,
    })
}

/// One value of `type_name` from its stored bytes.
fn decode(type_name: &str, b: Vec<u8>) -> Result<MetaValue> {
    if type_name == "string" {
        return Ok(MetaValue::String(
            String::from_utf8(b).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned()),
        ));
    }
    let Some(size) = fixed_size(type_name) else {
        return Ok(MetaValue::Unknown {
            type_name: type_name.to_string(),
            bytes: b,
        });
    };
    if b.len() != size {
        return corrupt(format!(
            "{type_name} metadata of {} bytes, {size} expected",
            b.len()
        ));
    }
    Ok(match type_name {
        "bool" => MetaValue::Bool(b[0] != 0),
        "half" => MetaValue::Half(f16::from_le_bytes([b[0], b[1]])),
        "float" => MetaValue::Float(f32s::<1>(&b)[0]),
        "double" => MetaValue::Double(f64s::<1>(&b)[0]),
        "int32" | "ptidx32" => MetaValue::Int32(i32s::<1>(&b)[0]),
        "int64" | "ptidx64" => MetaValue::Int64(i64::from_le_bytes(b[..8].try_into().expect("8 bytes"))),
        "vec2i" => MetaValue::Vec2i(i32s(&b)),
        "vec2s" => MetaValue::Vec2s(f32s(&b)),
        "vec2d" => MetaValue::Vec2d(f64s(&b)),
        "vec3i" => MetaValue::Vec3i(IVec3::from_array(i32s(&b))),
        "vec3s" => MetaValue::Vec3s(Vec3::from_array(f32s(&b))),
        "vec3d" => MetaValue::Vec3d(DVec3::from_array(f64s(&b))),
        "vec4i" => MetaValue::Vec4i(IVec4::from_array(i32s(&b))),
        "vec4s" => MetaValue::Vec4s(Vec4::from_array(f32s(&b))),
        "vec4d" => MetaValue::Vec4d(DVec4::from_array(f64s(&b))),
        // The format stores matrices row by row; row r becomes glam's
        // column r, as in the maps (see `voxelle_grid::Rows`).
        "mat4s" => MetaValue::Mat4s(Mat4::from_cols_array(&f32s(&b))),
        "mat4d" => MetaValue::Mat4d(DMat4::from_cols_array(&f64s(&b))),
        _ => unreachable!("every fixed-size type is decoded"),
    })
}

/// A metadata map: a `u32` count, then per item its name, its type name, a
/// `u32` byte count and the bytes. Items of an unregistered type whose name
/// starts with `__` are dropped, as the reference library does.
pub(crate) fn metadata<R: Read + Seek>(src: &mut Source<R>) -> Result<Metadata> {
    let count = src.u32()?;
    // Each item takes at least 12 bytes.
    src.need(u64::from(count) * 12)?;
    let mut m = Metadata::new();
    for _ in 0..count {
        let name = src.string()?;
        let type_name = src.string()?;
        let n = src.u32()?;
        let bytes = src.bytes(u64::from(n))?;
        let value = decode(&type_name, bytes)?;
        if matches!(value, MetaValue::Unknown { .. }) && type_name.starts_with("__") {
            continue;
        }
        m.insert(name, value);
    }
    Ok(m)
}

fn v3<R: Read + Seek>(src: &mut Source<R>) -> Result<DVec3> {
    Ok(DVec3::new(src.f64()?, src.f64()?, src.f64()?))
}

fn rows<R: Read + Seek>(src: &mut Source<R>) -> Result<Rows> {
    let mut m = [[0.0; 4]; 4];
    for row in &mut m {
        for x in row.iter_mut() {
            *x = src.f64()?;
        }
    }
    Ok(m)
}

/// The kind and parameters of a linear map, as stored after its type name.
/// The scale maps store their reciprocals and derived terms too; those are
/// read past and recomputed (the reference's writer derives them the same
/// way).
fn linear_kind<R: Read + Seek>(src: &mut Source<R>, type_name: &str) -> Result<MapKind> {
    Ok(match type_name {
        "TranslationMap" => MapKind::Translation { t: v3(src)? },
        "ScaleMap" | "UniformScaleMap" => {
            let s = v3(src)?;
            src.skip(4 * 24)?; // voxel size, 1/s, 1/s², 1/(2s)
            if type_name == "ScaleMap" {
                MapKind::Scale { s }
            } else {
                MapKind::UniformScale { s: s.x }
            }
        }
        "ScaleTranslateMap" | "UniformScaleTranslateMap" => {
            let t = v3(src)?;
            let s = v3(src)?;
            src.skip(4 * 24)?;
            if type_name == "ScaleTranslateMap" {
                MapKind::ScaleTranslate { s, t }
            } else {
                MapKind::UniformScaleTranslate { s: s.x, t }
            }
        }
        "AffineMap" => MapKind::Affine { m: rows(src)? },
        "UnitaryMap" => MapKind::Unitary { m: rows(src)? },
        other => return Err(Error::Unsupported(format!("map {other}"))),
    })
}

/// The 4×4 matrix of a linear map, in row convention.
fn linear_rows(kind: &MapKind) -> Rows {
    let diag = |s: DVec3, t: DVec3| {
        [
            [s.x, 0.0, 0.0, 0.0],
            [0.0, s.y, 0.0, 0.0],
            [0.0, 0.0, s.z, 0.0],
            [t.x, t.y, t.z, 1.0],
        ]
    };
    match *kind {
        MapKind::Translation { t } => diag(DVec3::ONE, t),
        MapKind::Scale { s } => diag(s, DVec3::ZERO),
        MapKind::UniformScale { s } => diag(DVec3::splat(s), DVec3::ZERO),
        MapKind::ScaleTranslate { s, t } => diag(s, t),
        MapKind::UniformScaleTranslate { s, t } => diag(DVec3::splat(s), t),
        MapKind::Affine { m } | MapKind::Unitary { m } => m,
        MapKind::NonlinearFrustum { .. } => unreachable!("a linear map"),
    }
}

/// A transform: the map's type name, then its parameters.
pub(crate) fn transform<R: Read + Seek>(src: &mut Source<R>) -> Result<Map> {
    let type_name = src.string()?;
    let kind = if type_name == "NonlinearFrustumMap" {
        let bbox_min = v3(src)?;
        let bbox_max = v3(src)?;
        let taper = src.f64()?;
        let depth = src.f64()?;
        let second_type = src.string()?;
        let second = linear_kind(src, &second_type)?;
        MapKind::NonlinearFrustum {
            bbox_min,
            bbox_max,
            taper,
            depth,
            second: linear_rows(&second),
        }
    } else {
        linear_kind(src, &type_name)?
    };
    Map::new(kind).ok_or_else(|| Error::Corrupt(format!("a {type_name} that does not apply")))
}
