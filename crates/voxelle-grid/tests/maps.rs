// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The maps against the reference library.
//!
//! `tests/oracle/maps.txt` was written by `oracle/maps.cpp` (OpenVDB, the
//! commit in `tests/oracle/oracle.txt`, built by `docker/Dockerfile.oracle`):
//! one line per map with its parameters, then one line per point with the
//! point, its forward image and its inverse image, every double as the hex of
//! its bits. The forward maps and the scale and translation inverses must
//! give the same bits; the inverses that go through a 4×4 inverse are
//! compared within `INVERSE_ULPS`, because `glam` inverts the matrix with
//! another algorithm than the reference.

use voxelle::glam::DVec3;
use voxelle_grid::{Map, MapKind, Rows};

/// The largest difference allowed, in units in the last place, between our
/// inverse and the reference's when the inverse goes through a matrix
/// inverse. The largest measured on the oracle's points is 37; the bound
/// leaves room for another compiler, not for another formula.
const INVERSE_ULPS: u64 = 64;

const ORACLE: &str = include_str!("oracle/maps.txt");

fn f(word: &str) -> f64 {
    f64::from_bits(u64::from_str_radix(word, 16).expect("a hex double"))
}

fn v3(w: &[&str]) -> DVec3 {
    DVec3::new(f(w[0]), f(w[1]), f(w[2]))
}

fn rows(w: &[&str]) -> Rows {
    let mut m = [[0.0; 4]; 4];
    for r in 0..4 {
        for c in 0..4 {
            m[r][c] = f(w[r * 4 + c]);
        }
    }
    m
}

fn map(name: &str, w: &[&str]) -> Map {
    let kind = match name {
        "TranslationMap" => MapKind::Translation { t: v3(w) },
        "ScaleMap" => MapKind::Scale { s: v3(w) },
        "UniformScaleMap" => MapKind::UniformScale { s: f(w[0]) },
        "ScaleTranslateMap" => MapKind::ScaleTranslate {
            s: v3(w),
            t: v3(&w[3..]),
        },
        "UniformScaleTranslateMap" => MapKind::UniformScaleTranslate {
            s: f(w[0]),
            t: v3(&w[1..]),
        },
        "UnitaryMap" => MapKind::Unitary { m: rows(w) },
        "AffineMap" => MapKind::Affine { m: rows(w) },
        "NonlinearFrustumMap" => MapKind::NonlinearFrustum {
            bbox_min: v3(w),
            bbox_max: v3(&w[3..]),
            taper: f(w[6]),
            depth: f(w[7]),
            second: rows(&w[8..]),
        },
        other => panic!("unknown map {other}"),
    };
    let m = Map::new(kind).expect("the oracle's maps apply");
    assert_eq!(m.type_name(), name);
    m
}

fn ulps(a: f64, b: f64) -> u64 {
    if a.to_bits() == b.to_bits() {
        return 0;
    }
    // Order the bit patterns so that adjacent doubles are adjacent integers.
    let key = |x: f64| {
        let i = x.to_bits() as i64;
        if i < 0 { i64::MIN - i } else { i }
    };
    key(a).abs_diff(key(b))
}

struct Case {
    name: String,
    map: Map,
    points: Vec<[DVec3; 3]>,
}

fn cases() -> Vec<Case> {
    let mut out: Vec<Case> = Vec::new();
    for line in ORACLE.lines() {
        let w: Vec<&str> = line.split_whitespace().collect();
        match w.first() {
            Some(&"map") => out.push(Case {
                name: w[1].to_string(),
                map: map(w[1], &w[2..]),
                points: Vec::new(),
            }),
            Some(&"p") => {
                out.last_mut()
                    .expect("a map first")
                    .points
                    .push([v3(&w[1..]), v3(&w[4..]), v3(&w[7..])])
            }
            _ => {}
        }
    }
    out
}

#[test]
fn the_oracle_holds_every_map_kind() {
    let names: Vec<String> = cases().into_iter().map(|c| c.name).collect();
    assert_eq!(
        names,
        [
            "TranslationMap",
            "ScaleMap",
            "UniformScaleMap",
            "ScaleTranslateMap",
            "UniformScaleTranslateMap",
            "UnitaryMap",
            "AffineMap",
            "NonlinearFrustumMap"
        ]
    );
    assert!(cases().iter().all(|c| c.points.len() >= 50));
}

#[test]
fn forward_maps_give_the_reference_bits() {
    for c in cases() {
        for [p, fwd, _] in &c.points {
            let got = c.map.index_to_world(*p);
            assert!(
                got.to_array().map(f64::to_bits) == fwd.to_array().map(f64::to_bits),
                "{}: map({p:?}) = {got:?}, reference {fwd:?}",
                c.name
            );
        }
    }
}

#[test]
fn inverse_maps_give_the_reference_bits_or_stay_within_the_bound() {
    let mut worst = 0;
    for c in cases() {
        let through_matrix = matches!(
            c.name.as_str(),
            "UnitaryMap" | "AffineMap" | "NonlinearFrustumMap"
        );
        for [p, _, inv] in &c.points {
            let got = c.map.world_to_index(*p);
            for k in 0..3 {
                let d = ulps(got[k], inv[k]);
                if through_matrix {
                    worst = worst.max(d);
                    assert!(
                        d <= INVERSE_ULPS,
                        "{}: inverse({p:?})[{k}] {} ulps off",
                        c.name,
                        d
                    );
                } else {
                    assert_eq!(d, 0, "{}: inverse({p:?}) = {got:?}, reference {inv:?}", c.name);
                }
            }
        }
    }
    println!("largest inverse difference through a matrix: {worst} ulps");
}
