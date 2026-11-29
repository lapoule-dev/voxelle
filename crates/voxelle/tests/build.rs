// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! Building a tree node by node, and walking its nodes back.

use voxelle::{Coord, NodeVisitor, Tree, TreeBuilder};

#[derive(Debug, PartialEq)]
enum Ev {
    RootTile(Coord, i32, bool),
    Upper(Coord),
    Lower(usize, Coord),
    Tile(u32, usize, i32, bool),
    Leaf(usize, Coord, Vec<u64>, Vec<i32>),
}

#[derive(Default)]
struct Log(Vec<Ev>);

impl NodeVisitor<i32> for Log {
    fn root_tile(&mut self, o: Coord, v: i32, a: bool) {
        self.0.push(Ev::RootTile(o, v, a));
    }
    fn upper(&mut self, o: Coord) {
        self.0.push(Ev::Upper(o));
    }
    fn lower(&mut self, s: usize, o: Coord) {
        self.0.push(Ev::Lower(s, o));
    }
    fn tile(&mut self, level: u32, s: usize, v: i32, a: bool) {
        // Only the tiles that differ from the inactive background, to keep
        // the log short.
        if v != -1 || a {
            self.0.push(Ev::Tile(level, s, v, a));
        }
    }
    fn leaf(&mut self, s: usize, o: Coord, m: &[u64], v: &dyn Fn(usize) -> i32) {
        self.0.push(Ev::Leaf(s, o, m.to_vec(), (0..512).map(v).collect()));
    }
}

fn built() -> Tree<i32> {
    let mut b = TreeBuilder::<i32>::new(-1);
    b.root_tile(Coord::new(8192, 0, 0), 7, true).unwrap();
    let u = b.upper(Coord::new(-4096 + 5, 3, 0)).unwrap(); // aligned down to -4096
    let mut vm = vec![0u64; 512];
    vm[0] = 0b10; // slot 1 active
    b.upper_tiles(u, &vm, |i| if i == 1 { 11 } else { -1 }).unwrap();
    // Slot (1, 0, 2) of the upper node: offset 1 << 10 | 2.
    let l = b.lower(u, (1 << 10) | 2).unwrap();
    b.lower_tile(l, 5, 22, false).unwrap();
    let f = b.leaf(l, (3 << 8) | 1).unwrap();
    let mut m = vec![0u64; 8];
    m[0] = 1 | 1 << 9;
    b.leaf_voxels(f, &m, |i| i as i32 * 10).unwrap();
    b.finish()
}

#[test]
fn a_built_tree_reads_what_was_put_in_each_slot() {
    let t = built();
    assert_eq!(t.probe(Coord::new(8192 + 4000, 17, 4095)), (7, true), "root tile");
    let u = Coord::new(-4096, 0, 0);
    // Upper slot 1 is (0, 0, 1) in 128-voxel steps.
    assert_eq!(t.probe(Coord::new(u.x, 0, 128 + 3)), (11, true), "upper tile");
    // The lower node at upper slot (1, 0, 2): origin (u.x + 128, 0, 256).
    let lo = Coord::new(u.x + 128, 0, 256);
    assert_eq!(
        t.probe(Coord::new(lo.x, lo.y, lo.z + 5 * 8 + 1)),
        (22, false),
        "lower tile"
    );
    // The leaf at lower slot (3, 0, 1): origin lo + (24, 0, 8).
    let fo = Coord::new(lo.x + 24, lo.y, lo.z + 8);
    assert_eq!(t.probe(fo), (0, true));
    assert_eq!(
        t.probe(Coord::new(fo.x, fo.y + 1, fo.z + 1)),
        (90, true),
        "voxel 9 = (0, 1, 1)"
    );
    assert_eq!(t.probe(Coord::new(fo.x + 7, fo.y + 7, fo.z + 7)), (5110, false));
    assert_eq!(t.probe(Coord::new(0, 0, 0)), (-1, false), "background");
    assert_eq!(t.active_voxel_count(), 4096u64.pow(3) + 128u64.pow(3) + 2);
}

#[test]
fn a_visit_reports_the_nodes_in_tree_order_with_their_origins() {
    let mut log = Log::default();
    built().visit(&mut log);
    let lo = Coord::new(-4096 + 128, 0, 256);
    let fo = Coord::new(lo.x + 24, lo.y, lo.z + 8);
    let Ev::Leaf(_, _, ref m, ref v) = log.0[4] else {
        panic!("{:?}", log.0)
    };
    let (m, v) = (m.clone(), v.clone());
    assert_eq!(
        log.0,
        vec![
            Ev::Upper(Coord::new(-4096, 0, 0)),
            Ev::Tile(2, 1, 11, true),
            Ev::Lower((1 << 10) | 2, lo),
            Ev::Tile(1, 5, 22, false),
            Ev::Leaf((3 << 8) | 1, fo, m.clone(), v.clone()),
            Ev::RootTile(Coord::new(8192, 0, 0), 7, true),
        ]
    );
    assert_eq!(m[0], 1 | 1 << 9);
    assert_eq!(v[511], 5110);
}

#[test]
fn misplaced_nodes_are_refused() {
    let mut b = TreeBuilder::<i32>::new(0);
    let u = b.upper(Coord::new(0, 0, 0)).unwrap();
    assert!(
        b.upper(Coord::new(100, 0, 0)).is_err(),
        "the same root entry twice"
    );
    assert!(b.root_tile(Coord::new(4095, 0, 0), 1, true).is_err());
    assert!(b.lower(u, 1 << 15).is_err(), "slot out of range");
    let l = b.lower(u, 3).unwrap();
    assert!(b.lower(u, 3).is_err(), "slot taken");
    assert!(b.upper_tile(u, 3, 1, true).is_err(), "a tile over a child");
    assert!(b.leaf(l, 4096).is_err());
    assert!(b.upper_tiles(u, &[0; 3], |_| 0).is_err(), "a short mask");
    let f = b.leaf(l, 0).unwrap();
    assert!(b.leaf_voxels(f, &[0; 7], |_| 0).is_err());
}
