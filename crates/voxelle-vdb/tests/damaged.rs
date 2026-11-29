// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! Damaged files: the reader returns an error or a grid, never panics,
//! whatever bytes it is given.
//!
//! A mutation fuzzer over the oracle's fixtures: each case takes a fixture
//! and flips, overwrites, truncates, inserts or repeats bytes, then opens
//! the result and reads every grid, with and without a clip box. A panic
//! fails the case; proptest shrinks it to the smallest damage that panics.

use std::io::{Cursor, Read};

use proptest::prelude::*;
use voxelle::{Coord, CoordBBox};
use voxelle_vdb::{ReadOptions, VdbFile};

const FIXTURES: &[&str] = &[
    "types_none.vdb",
    "types_zip.vdb",
    "types_mask.vdb",
    "types_blosc.vdb",
    "types_blosc_mask.vdb",
    "levelset_none.vdb",
    "levelset_blosc_mask.vdb",
    "half_none.vdb",
    "half_blosc_mask.vdb",
    "half_zip_mask.vdb",
    "maps.vdb",
    "instance.vdb",
    "stream.vdb",
];

fn load(name: &str) -> Vec<u8> {
    let gz = std::fs::read(format!("{}/tests/data/{name}.gz", env!("CARGO_MANIFEST_DIR"))).expect("fixture");
    let mut out = Vec::new();
    flate2::read::GzDecoder::new(&gz[..])
        .read_to_end(&mut out)
        .expect("gzip");
    out
}

/// The fixtures, decompressed once for all the cases.
fn fixture(name: &str) -> Vec<u8> {
    static ALL: std::sync::OnceLock<Vec<(&'static str, Vec<u8>)>> = std::sync::OnceLock::new();
    let all = ALL.get_or_init(|| FIXTURES.iter().map(|n| (*n, load(n))).collect());
    all.iter()
        .find(|(n, _)| *n == name)
        .map_or_else(|| load(name), |(_, b)| b.clone())
}

#[derive(Clone, Debug)]
enum Damage {
    /// XOR a byte (position as a fraction of the length).
    Flip(f64, u8),
    /// Overwrite 8 bytes with an extreme integer (a size or a count).
    Count(f64, i64),
    /// Cut the file.
    Truncate(f64),
    /// Insert bytes.
    Insert(f64, Vec<u8>),
    /// Repeat a slice.
    Repeat(f64, usize),
}

fn damage() -> impl Strategy<Value = Damage> {
    let at = 0.0..1.0f64;
    prop_oneof![
        4 => (at.clone(), 1..=255u8).prop_map(|(a, b)| Damage::Flip(a, b)),
        3 => (at.clone(), prop_oneof![Just(-1i64), Just(i64::MAX), Just(i64::MIN), Just(0x7fff_ffff), Just(1 << 40), any::<i64>()])
            .prop_map(|(a, v)| Damage::Count(a, v)),
        1 => at.clone().prop_map(Damage::Truncate),
        1 => (at.clone(), prop::collection::vec(any::<u8>(), 1..16)).prop_map(|(a, v)| Damage::Insert(a, v)),
        1 => (at, 1..64usize).prop_map(|(a, n)| Damage::Repeat(a, n)),
    ]
}

fn apply(mut b: Vec<u8>, d: &[Damage]) -> Vec<u8> {
    for d in d {
        let at = |f: f64, b: &Vec<u8>| ((f * b.len() as f64) as usize).min(b.len().saturating_sub(1));
        match d {
            Damage::Flip(f, x) if !b.is_empty() => {
                let i = at(*f, &b);
                b[i] ^= x;
            }
            Damage::Count(f, v) if b.len() >= 8 => {
                let i = at(*f, &b).min(b.len() - 8);
                b[i..i + 8].copy_from_slice(&v.to_le_bytes());
            }
            Damage::Truncate(f) => b.truncate((f * b.len() as f64) as usize),
            Damage::Insert(f, v) => {
                let i = at(*f, &b);
                b.splice(i..i, v.iter().copied());
            }
            Damage::Repeat(f, n) if !b.is_empty() => {
                let i = at(*f, &b);
                let s: Vec<u8> = b[i..(i + n).min(b.len())].to_vec();
                b.splice(i..i, s);
            }
            _ => {}
        }
    }
    b
}

fn read_everything(bytes: Vec<u8>) {
    let Ok(mut f) = VdbFile::open(Cursor::new(bytes)) else {
        return;
    };
    let clip = ReadOptions {
        clip: Some(CoordBBox::new(Coord::new(-30, -30, -30), Coord::new(40, 40, 40))),
    };
    for i in 0..f.grids().len() {
        let _ = f.read(i, &ReadOptions::default());
        let _ = f.read(i, &clip);
    }
}

proptest! {
    // 2048 cases; VOXELLE_FUZZ_CASES sets another count (more for a long
    // run, fewer while mutation testing the decoder's results).
    #![proptest_config(ProptestConfig::with_cases(
        std::env::var("VOXELLE_FUZZ_CASES").ok().and_then(|v| v.parse().ok()).unwrap_or(2048)
    ))]

    #[test]
    fn damaged_files_never_panic(file in 0..FIXTURES.len(), damages in prop::collection::vec(damage(), 1..4)) {
        read_everything(apply(fixture(FIXTURES[file]), &damages));
    }
}

#[test]
fn every_prefix_of_a_small_file_is_an_error_or_a_grid() {
    let b = fixture("instance.vdb");
    for n in (0..b.len()).step_by(97) {
        read_everything(b[..n].to_vec());
    }
}

#[test]
fn files_that_are_not_vdb_are_refused() {
    assert!(matches!(
        VdbFile::open(Cursor::new(b"not a vdb".to_vec())),
        Err(voxelle_vdb::Error::NotVdb)
    ));
    let mut b = fixture("maps.vdb");
    b[8..12].copy_from_slice(&221u32.to_le_bytes());
    assert!(matches!(
        VdbFile::open(Cursor::new(b)),
        Err(voxelle_vdb::Error::UnsupportedVersion(221))
    ));
}
