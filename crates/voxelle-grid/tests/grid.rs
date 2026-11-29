// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! Grids, classes, vector types, metadata and the transform's helpers.

use voxelle::glam::{DMat4, DVec3};
use voxelle::{Coord, Mask};
use voxelle_grid::{Grid, GridClass, Map, MapKind, MetaValue, Metadata, Transform, VecType};

#[test]
fn classes_and_vector_types_read_and_write_the_format_strings() {
    for (c, s) in [
        (GridClass::Unknown, "unknown"),
        (GridClass::LevelSet, "level set"),
        (GridClass::FogVolume, "fog volume"),
        (GridClass::Staggered, "staggered"),
    ] {
        assert_eq!(c.as_str(), s);
        assert_eq!(GridClass::parse(s), c);
    }
    assert_eq!(GridClass::parse("smoke"), GridClass::Unknown);
    for (v, s) in [
        (VecType::Invariant, "invariant"),
        (VecType::Covariant, "covariant"),
        (VecType::CovariantNormalize, "covariant normalize"),
        (VecType::ContravariantRelative, "contravariant relative"),
        (VecType::ContravariantAbsolute, "contravariant absolute"),
    ] {
        assert_eq!(v.as_str(), s);
        assert_eq!(VecType::parse(s), v);
    }
    assert_eq!(VecType::parse(""), VecType::Invariant);
}

#[test]
fn metadata_is_ordered_by_key_and_names_its_types() {
    let mut m = Metadata::new();
    m.insert("zeta", MetaValue::Float(1.5));
    m.insert("alpha", MetaValue::String("x".into()));
    m.insert(
        "custom",
        MetaValue::Unknown {
            type_name: "quatd".into(),
            bytes: vec![1, 2, 3],
        },
    );
    let keys: Vec<&str> = m.iter().map(|(k, _)| k).collect();
    assert_eq!(keys, ["alpha", "custom", "zeta"]);
    assert_eq!(m.get("custom").map(MetaValue::type_name), Some("quatd"));
    assert_eq!(MetaValue::Mat4d(DMat4::IDENTITY).type_name(), "mat4d");
    assert_eq!(m.insert("zeta", MetaValue::Int64(2)), Some(MetaValue::Float(1.5)));
    assert_eq!(m.remove("alpha"), Some(MetaValue::String("x".into())));
    assert_eq!(m.len(), 2);
}

#[test]
fn maps_that_cannot_apply_are_refused() {
    let mut m = [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    assert!(Map::new(MapKind::Affine { m }).is_some());
    m[0][3] = 0.5;
    assert!(
        Map::new(MapKind::Affine { m }).is_none(),
        "a projective matrix is not affine"
    );
    let id = [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    let frustum = |max: DVec3, taper: f64| {
        Map::new(MapKind::NonlinearFrustum {
            bbox_min: DVec3::ZERO,
            bbox_max: max,
            taper,
            depth: 1.0,
            second: id,
        })
    };
    assert!(frustum(DVec3::ONE, 0.5).is_some());
    assert!(frustum(DVec3::new(1.0, 0.0, 1.0), 0.5).is_none(), "a flat box");
    assert!(frustum(DVec3::ONE, 0.0).is_none(), "a zero taper");
}

#[test]
fn a_glam_matrix_maps_like_its_transform_point3() {
    let m = DMat4::from_scale_rotation_translation(
        DVec3::new(0.5, 2.0, 1.0),
        voxelle::glam::DQuat::from_rotation_z(0.3),
        DVec3::new(10.0, -1.0, 4.0),
    );
    let map = Map::affine_glam(m).expect("affine");
    let p = DVec3::new(3.0, -7.0, 2.0);
    let (a, b) = (map.index_to_world(p), m.transform_point3(p));
    assert!((a - b).abs().max_element() < 1e-12, "{a:?} vs {b:?}");
    assert!((map.world_to_index(a) - p).abs().max_element() < 1e-12);
}

#[test]
fn a_piece_maps_through_the_grid_map_and_an_integer_offset() {
    let t = Transform::new(Map::uniform_scale_translate(
        0.1,
        DVec3::new(1.0 / 3.0, 0.0, -5.0),
    ));
    let offset = Coord::new(4096, -128, 8);
    for c in [Coord::new(0, 0, 0), Coord::new(7, -3, 100)] {
        let in_piece = DVec3::new(c.x as f64, c.y as f64, c.z as f64);
        let whole = Coord::new(c.x + offset.x, c.y + offset.y, c.z + offset.z);
        assert_eq!(t.index_to_world_offset(in_piece, offset), t.voxel_to_world(whole));
    }
}

#[test]
fn a_grid_carries_its_tree_and_description() {
    let mut g = Grid::new("vel", voxelle::glam::Vec3::ZERO).with_class(GridClass::Staggered);
    g.vector_type = VecType::ContravariantRelative;
    g.tree.set(Coord::new(1, 2, 3), voxelle::glam::Vec3::X);
    assert_eq!(g.tree.active_voxel_count(), 1);
    assert_eq!(g.transform, Transform::default());
    assert_eq!(
        g.transform.voxel_to_world(Coord::new(1, 2, 3)),
        DVec3::new(1.0, 2.0, 3.0)
    );
    let m = Grid::new("mask", Mask);
    assert_eq!(m.class, GridClass::Unknown);
    assert!(m.tree.is_empty());
}
