// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The value types beyond `f32`: half floats, vectors, bit-packed `bool`,
//! value-less masks. Each is run against a `BTreeMap` model (writes, state
//! changes, fills, prunes) in the tiny 2-2-2 shape, where leaves and lower
//! nodes collapse, and the storage of `bool` and `Mask` leaves is measured.
//! `prune_inactive` depends only on the active masks and is covered by the
//! `f32` model tests.

use std::collections::BTreeMap;

use proptest::prelude::*;
use voxelle::glam::{DVec3, IVec3, Vec3};
use voxelle::half::f16;
use voxelle::{Coord, Mask, Tree, Value};

#[derive(Clone, Debug)]
enum Op<V> {
    Set(Coord, V),
    SetInactive(Coord, V),
    SetActive(Coord, bool),
    Fill(Coord, V, bool),
    Prune,
}

fn run<V: Value>(bg: V, ops: &[Op<V>]) -> Result<(), TestCaseError> {
    let mut tree = Tree::<V, 2, 2, 2>::new(bg);
    let mut model: BTreeMap<Coord, (V, bool)> = BTreeMap::new();
    let probe = |m: &BTreeMap<Coord, (V, bool)>, c: Coord| m.get(&c).copied().unwrap_or((bg, false));
    for op in ops {
        match *op {
            Op::Set(c, v) => {
                tree.set(c, v);
                model.insert(c, (v, true));
            }
            Op::SetInactive(c, v) => {
                tree.set_inactive(c, v);
                model.insert(c, (v, false));
            }
            Op::SetActive(c, a) => {
                tree.set_active(c, a);
                let (v, _) = probe(&model, c);
                model.insert(c, (v, a));
            }
            Op::Fill(at, v, a) => {
                // A whole leaf of 4³ voxels, so that it can collapse.
                let o = Coord::new(at.x & !3, at.y & !3, at.z & !3);
                for x in 0..4 {
                    for y in 0..4 {
                        for z in 0..4 {
                            let c = Coord::new(o.x + x, o.y + y, o.z + z);
                            if a {
                                tree.set(c, v);
                            } else {
                                tree.set_inactive(c, v);
                            }
                            model.insert(c, (v, a));
                        }
                    }
                }
            }
            Op::Prune => tree.prune(),
        }
    }
    for x in -6..6 {
        for y in -6..6 {
            for z in -6..6 {
                let c = Coord::new(x, y, z);
                let (v, a) = tree.probe(c);
                let (mv, ma) = probe(&model, c);
                prop_assert!(
                    v.same(&mv) && a == ma,
                    "at {c:?}: tree {:?} model {:?}",
                    (v, a),
                    (mv, ma)
                );
            }
        }
    }
    let active: Vec<Coord> = model.iter().filter(|(_, (_, a))| *a).map(|(c, _)| *c).collect();
    let mut from_tree: Vec<Coord> = tree.iter_active_voxels().map(|(c, _)| c).collect();
    from_tree.sort();
    prop_assert_eq!(from_tree, active);
    Ok(())
}

fn coord() -> impl Strategy<Value = Coord> {
    (-6..6i32, -6..6i32, -6..6i32).prop_map(|(x, y, z)| Coord::new(x, y, z))
}

fn ops<V: Value>(value: impl Strategy<Value = V> + Clone + 'static) -> impl Strategy<Value = Vec<Op<V>>> {
    let op = prop_oneof![
        4 => (coord(), value.clone()).prop_map(|(c, v)| Op::Set(c, v)),
        2 => (coord(), value.clone()).prop_map(|(c, v)| Op::SetInactive(c, v)),
        2 => (coord(), any::<bool>()).prop_map(|(c, a)| Op::SetActive(c, a)),
        2 => (coord(), value, any::<bool>()).prop_map(|(c, v, a)| Op::Fill(c, v, a)),
        2 => Just(Op::Prune),
    ];
    prop::collection::vec(op, 0..60)
}

fn small_f32() -> impl Strategy<Value = f32> + Clone {
    prop_oneof![Just(0.0f32), Just(-0.0), Just(1.0), Just(f32::NAN), -2.0f32..2.0]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    #[test]
    fn bool_trees_match_the_model(ops in ops(any::<bool>())) {
        run(false, &ops)?;
    }

    #[test]
    fn mask_trees_match_the_model(ops in ops(Just(Mask))) {
        run(Mask, &ops)?;
    }

    #[test]
    fn half_trees_match_the_model(ops in ops(small_f32().prop_map(f16::from_f32))) {
        run(f16::ZERO, &ops)?;
    }

    #[test]
    fn vec3_trees_match_the_model(ops in ops((small_f32(), small_f32(), small_f32()).prop_map(|(x, y, z)| Vec3::new(x, y, z)))) {
        run(Vec3::ZERO, &ops)?;
    }

    #[test]
    fn dvec3_trees_match_the_model(ops in ops((small_f32(), small_f32()).prop_map(|(x, y)| DVec3::new(x as f64, y as f64, 0.5)))) {
        run(DVec3::ZERO, &ops)?;
    }

    #[test]
    fn ivec3_trees_match_the_model(ops in ops((-2..2i32, -2..2i32).prop_map(|(x, y)| IVec3::new(x, y, 1)))) {
        run(IVec3::ZERO, &ops)?;
    }
}

#[test]
fn bool_leaves_hold_one_bit_per_voxel() {
    // Same tree with one voxel, as u8 (one byte a voxel) and as bool: the
    // internal levels cost the same (one byte a tile for both), the leaf
    // costs 512 bytes against 64.
    let mut bytes = Tree::<u8>::new(0);
    let mut bits = Tree::<bool>::new(false);
    bytes.set(Coord::new(3, 4, 5), 1);
    bits.set(Coord::new(3, 4, 5), true);
    assert_eq!(bytes.stats().leaf_nodes, 1);
    assert_eq!(bits.stats().leaf_nodes, 1);
    assert_eq!(bytes.stats().heap_bytes - bits.stats().heap_bytes, 512 - 64);
}

#[test]
fn mask_trees_store_no_values() {
    // A mask tree holds only states: against u8, it saves the leaf's 512
    // bytes and every internal tile's byte (32³ + 16³ for one leaf's path).
    let mut bytes = Tree::<u8>::new(0);
    let mut mask = Tree::<Mask>::new(Mask);
    bytes.set(Coord::new(-1, 0, 7), 1);
    mask.set(Coord::new(-1, 0, 7), Mask);
    assert!(mask.is_active(Coord::new(-1, 0, 7)));
    assert!(!mask.is_active(Coord::new(-1, 0, 6)));
    assert_eq!(
        bytes.stats().heap_bytes - mask.stats().heap_bytes,
        512 + 32 * 32 * 32 + 16 * 16 * 16
    );
}

#[test]
fn a_bool_leaf_collapses_by_its_bits() {
    let mut t = Tree::<bool, 2, 2, 2>::new(false);
    for i in 0..64 {
        t.set(Coord::new(i / 16, (i / 4) % 4, i % 4), true);
    }
    assert_eq!(t.stats().leaf_nodes, 1);
    t.prune();
    assert_eq!(t.stats().leaf_nodes, 0);
    assert!(t.get(Coord::new(1, 2, 3)) && t.is_active(Coord::new(1, 2, 3)));
    // One voxel set back to false keeps the leaf.
    t.set(Coord::new(3, 3, 3), false);
    t.prune();
    assert_eq!(t.stats().leaf_nodes, 1);
    assert!(!t.get(Coord::new(3, 3, 3)) && t.get(Coord::new(3, 3, 2)));
}
