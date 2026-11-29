// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! A grid's tree as stored: the topology (root tiles, then each root
//! child's nodes depth first, with their masks and tile values, and each
//! leaf's active mask), then the leaf buffers in the same leaf order.
//!
//! With a clip box, every voxel outside the box reads as the inactive
//! background, as with the reference reader's clipped read; leaves entirely
//! outside are skipped in the file without being decoded.

use std::io::{Read, Seek};

use voxelle::{Coord, CoordBBox, LeafId, LowerId, Tree, TreeBuilder, UpperId, Value};

use crate::error::{Result, corrupt};
use crate::source::Source;
use crate::value::{Coding, FileValue, values};

const UPPER_LOG2: u32 = 12;
const LOWER_LOG2: u32 = 7;
const LEAF_LOG2: u32 = 3;
const UPPER_SLOTS: usize = 1 << 15;
const LOWER_SLOTS: usize = 1 << 12;
const LEAF_VOXELS: usize = 1 << 9;

/// How a grid's leaves store their values.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LeafKind {
    /// A value array per leaf (every type but `bool` and the mask).
    Scalar,
    /// The active mask, the origin, and a bit mask of values.
    Bool,
    /// The active mask and the origin: the value is the active state.
    Mask,
}

/// How much of a node the clip box keeps.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Part {
    All,
    Some,
    None,
}

fn node_box(origin: Coord, log2: u32) -> CoordBBox {
    let e = (1i32 << log2) - 1;
    CoordBBox::new(
        origin,
        Coord::new(
            origin.x.wrapping_add(e),
            origin.y.wrapping_add(e),
            origin.z.wrapping_add(e),
        ),
    )
}

fn part(clip: Option<&CoordBBox>, b: CoordBBox) -> Part {
    let Some(c) = clip else { return Part::All };
    let outside = b.max.x < c.min.x
        || b.max.y < c.min.y
        || b.max.z < c.min.z
        || b.min.x > c.max.x
        || b.min.y > c.max.y
        || b.min.z > c.max.z;
    if outside {
        return Part::None;
    }
    let inside = b.min.x >= c.min.x
        && b.min.y >= c.min.y
        && b.min.z >= c.min.z
        && b.max.x <= c.max.x
        && b.max.y <= c.max.y
        && b.max.z <= c.max.z;
    if inside { Part::All } else { Part::Some }
}

/// The origin of the upper node holding `c`.
fn upper_key(c: Coord) -> Coord {
    let m = !((1i32 << UPPER_LOG2) - 1);
    Coord::new(c.x & m, c.y & m, c.z & m)
}

fn slot_origin(origin: Coord, i: usize, log2: u32, child_log2: u32) -> Coord {
    let m = (1usize << log2) - 1;
    let at = |s: u32| (((i >> s) & m) as i32) << child_log2;
    Coord::new(
        origin.x.wrapping_add(at(2 * log2)),
        origin.y.wrapping_add(at(log2)),
        origin.z.wrapping_add(at(0)),
    )
}

fn bit(mask: &[u64], i: usize) -> bool {
    mask[i / 64] >> (i % 64) & 1 != 0
}

/// A leaf whose buffer comes later in the file.
struct Pending {
    leaf: Option<LeafId>,
    origin: Coord,
    mask: Vec<u64>,
    clip: bool,
}

struct Reader<'a, S: FileValue, V: Value> {
    kind: LeafKind,
    skip_all: bool,
    coding: Coding,
    clip: Option<&'a CoordBBox>,
    background_s: S,
    background: V,
    conv: &'a dyn Fn(S) -> V,
    b: TreeBuilder<V>,
    leaves: Vec<Pending>,
}

impl<S: FileValue, V: Value> Reader<'_, S, V> {
    fn part(&self, b: CoordBBox) -> Part {
        if self.skip_all {
            Part::None
        } else {
            part(self.clip, b)
        }
    }

    /// A tile's value (for a mask grid, whose type holds nothing, the
    /// stored value is ignored: the state is the value).
    fn value(&self, s: S, _active: bool) -> V {
        (self.conv)(s)
    }

    /// A tile of `(value, active)` over the slot `slot` of a node, clipped:
    /// cut into a node of the level below when the box cuts it.
    fn clipped_upper_tile(&mut self, u: UpperId, slot: usize, origin: Coord, v: V, a: bool) -> Result<()> {
        match self.part(node_box(origin, LOWER_LOG2)) {
            Part::All => self.b.upper_tile(u, slot, v, a)?,
            Part::None => self.b.upper_tile(u, slot, self.background, false)?,
            Part::Some => {
                let l = self.b.lower(u, slot)?;
                for j in 0..LOWER_SLOTS {
                    let o = slot_origin(origin, j, 4, LEAF_LOG2);
                    self.clipped_lower_tile(l, j, o, v, a)?;
                }
            }
        }
        Ok(())
    }

    fn clipped_lower_tile(&mut self, l: LowerId, slot: usize, origin: Coord, v: V, a: bool) -> Result<()> {
        match self.part(node_box(origin, LEAF_LOG2)) {
            Part::All => self.b.lower_tile(l, slot, v, a)?,
            Part::None => self.b.lower_tile(l, slot, self.background, false)?,
            Part::Some => {
                let f = self.b.leaf(l, slot)?;
                let clip = *self.clip.expect("a clip box");
                for i in 0..LEAF_VOXELS {
                    let c = slot_origin(origin, i, 3, 0);
                    if clip.contains(c) {
                        self.b.set_leaf_voxel(f, i, v, a);
                    }
                }
            }
        }
        Ok(())
    }

    fn root<R: Read + Seek>(&mut self, src: &mut Source<R>) -> Result<()> {
        let tiles = src.u32()?;
        let children = src.u32()?;
        src.need(u64::from(tiles) * (13 + S::SIZE as u64) + u64::from(children) * 12)?;
        for _ in 0..tiles {
            let o = Coord::new(src.i32()?, src.i32()?, src.i32()?);
            let s = S::from_le(&src.bytes(S::SIZE as u64)?);
            let a = src.u8()? != 0;
            let v = self.value(s, a);
            let k = node_box(upper_key(o), UPPER_LOG2);
            match self.part(k) {
                Part::All => self.b.root_tile(k.min, v, a)?,
                Part::None => {}
                Part::Some => {
                    let u = self.b.upper(k.min)?;
                    for i in 0..UPPER_SLOTS {
                        let so = slot_origin(k.min, i, 5, LOWER_LOG2);
                        self.clipped_upper_tile(u, i, so, v, a)?;
                    }
                }
            }
        }
        for _ in 0..children {
            let o = Coord::new(src.i32()?, src.i32()?, src.i32()?);
            let k = upper_key(o);
            self.upper(src, k)?;
        }
        Ok(())
    }

    fn masks<R: Read + Seek>(src: &mut Source<R>, slots: usize) -> Result<(Vec<u64>, Vec<u64>)> {
        let child = src.mask(slots / 64)?;
        let value = src.mask(slots / 64)?;
        Ok((child, value))
    }

    // The slot index names a mask bit, a value and an origin at once.
    #[allow(clippy::needless_range_loop)]
    fn upper<R: Read + Seek>(&mut self, src: &mut Source<R>, origin: Coord) -> Result<()> {
        let (cm, vm) = Self::masks(src, UPPER_SLOTS)?;
        let p = self.part(node_box(origin, UPPER_LOG2));
        let mut vals = Vec::new();
        let out = if p == Part::None { None } else { Some(&mut vals) };
        values::<S, R>(src, UPPER_SLOTS, &vm, self.background_s, self.coding, out)?;
        let u = if p == Part::None {
            None
        } else {
            Some(self.b.upper(origin)?)
        };
        for i in 0..UPPER_SLOTS {
            let so = slot_origin(origin, i, 5, LOWER_LOG2);
            if bit(&cm, i) {
                let child_part = if p == Part::All {
                    Part::All
                } else {
                    self.part(node_box(so, LOWER_LOG2))
                };
                match (u, child_part) {
                    (Some(u), Part::All | Part::Some) => {
                        let l = self.b.lower(u, i)?;
                        self.lower(src, so, Some(l), child_part)?;
                    }
                    (u, _) => {
                        if let Some(u) = u {
                            self.b.upper_tile(u, i, self.background, false)?;
                        }
                        self.lower(src, so, None, Part::None)?;
                    }
                }
            } else if let Some(u) = u {
                let a = bit(&vm, i);
                let v = self.value(vals[i], a);
                if p == Part::All {
                    self.b.upper_tile(u, i, v, a)?;
                } else {
                    self.clipped_upper_tile(u, i, so, v, a)?;
                }
            }
        }
        Ok(())
    }

    #[allow(clippy::needless_range_loop)]
    fn lower<R: Read + Seek>(
        &mut self,
        src: &mut Source<R>,
        origin: Coord,
        l: Option<LowerId>,
        p: Part,
    ) -> Result<()> {
        let (cm, vm) = Self::masks(src, LOWER_SLOTS)?;
        let mut vals = Vec::new();
        let out = if l.is_none() { None } else { Some(&mut vals) };
        values::<S, R>(src, LOWER_SLOTS, &vm, self.background_s, self.coding, out)?;
        for j in 0..LOWER_SLOTS {
            let fo = slot_origin(origin, j, 4, LEAF_LOG2);
            if bit(&cm, j) {
                let mask = src.mask(LEAF_VOXELS / 64)?;
                let leaf_part = if p == Part::All {
                    Part::All
                } else {
                    self.part(node_box(fo, LEAF_LOG2))
                };
                let leaf = match (l, leaf_part) {
                    (Some(l), Part::All | Part::Some) => Some(self.b.leaf(l, j)?),
                    (Some(l), Part::None) => {
                        self.b.lower_tile(l, j, self.background, false)?;
                        None
                    }
                    (None, _) => None,
                };
                self.leaves.push(Pending {
                    leaf,
                    origin: fo,
                    mask,
                    clip: leaf_part == Part::Some,
                });
            } else if let Some(l) = l {
                let a = bit(&vm, j);
                let v = self.value(vals[j], a);
                if p == Part::All {
                    self.b.lower_tile(l, j, v, a)?;
                } else {
                    self.clipped_lower_tile(l, j, fo, v, a)?;
                }
            }
        }
        Ok(())
    }

    fn buffers<R: Read + Seek>(&mut self, src: &mut Source<R>) -> Result<()> {
        let leaves = std::mem::take(&mut self.leaves);
        let mut vals: Vec<S> = Vec::new();
        for p in leaves {
            match self.kind {
                LeafKind::Scalar => {
                    // The active mask again (the topology's is the one kept).
                    src.skip(64)?;
                    let out = if p.leaf.is_some() { Some(&mut vals) } else { None };
                    values::<S, R>(src, LEAF_VOXELS, &p.mask, self.background_s, self.coding, out)?;
                    if let Some(f) = p.leaf {
                        self.b.leaf_voxels(f, &p.mask, |i| (self.conv)(vals[i]))?;
                    }
                }
                LeafKind::Bool | LeafKind::Mask => {
                    let mask = src.mask(LEAF_VOXELS / 64)?;
                    let o = Coord::new(src.i32()?, src.i32()?, src.i32()?);
                    if o != p.origin {
                        return corrupt(format!("leaf buffer at {o:?} for the leaf at {:?}", p.origin));
                    }
                    let bits = if self.kind == LeafKind::Bool {
                        Some(src.mask(LEAF_VOXELS / 64)?)
                    } else {
                        None
                    };
                    if let Some(f) = p.leaf {
                        let conv = self.conv;
                        self.b.leaf_voxels(f, &mask, |i| {
                            let on = bits.as_ref().map_or(bit(&mask, i), |b| bit(b, i));
                            conv(S::from_le(&[u8::from(on)]))
                        })?;
                    }
                }
            }
            if let (Some(f), true) = (p.leaf, p.clip) {
                let clip = *self.clip.expect("a clip box");
                for i in 0..LEAF_VOXELS {
                    if !clip.contains(slot_origin(p.origin, i, 3, 0)) {
                        self.b.set_leaf_voxel(f, i, self.background, false);
                    }
                }
            }
        }
        Ok(())
    }
}

/// Reads a tree stored with values of type `S`, giving a tree of `V`
/// through `conv`; `clip`, in index space, keeps only the voxels inside.
///
/// With `skip_all`, nothing is built: the tree is only walked past, its
/// leaf buffers skipped by their sizes (an empty tree is returned).
pub(crate) fn read<S: FileValue, V: Value, R: Read + Seek>(
    src: &mut Source<R>,
    kind: LeafKind,
    coding: Coding,
    clip: Option<&CoordBBox>,
    skip_all: bool,
    conv: &dyn Fn(S) -> V,
) -> Result<Tree<V>> {
    // The buffer count: always 1 since multi-buffer trees were dropped; the
    // reference library warns on another count and reads on, as here.
    let _buffer_count = src.i32()?;
    let background_s = S::from_le(&src.bytes(S::SIZE as u64)?);
    let background = conv(background_s);
    let mut r = Reader {
        kind,
        skip_all,
        coding,
        clip,
        background_s,
        background,
        conv,
        b: TreeBuilder::new(background),
        leaves: Vec::new(),
    };
    r.root(src)?;
    r.buffers(src)?;
    Ok(r.b.finish())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_root_child_origin_is_aligned_down_to_its_upper_node() {
        // The reference masks the origins it reads; it never writes an
        // unaligned one, so no fixture has one.
        assert_eq!(upper_key(Coord::new(-1, 4100, 5)), Coord::new(-4096, 4096, 0));
        assert_eq!(
            upper_key(Coord::new(4095, -4097, 8191)),
            Coord::new(0, -8192, 4096)
        );
    }
}
