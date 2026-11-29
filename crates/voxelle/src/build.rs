// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! Building a tree node by node, and walking its nodes.
//!
//! A reader of a file that stores the tree's own structure (root tiles,
//! internal nodes with their tiles, leaves) builds it with a
//! [`TreeBuilder`], top down, so that the tree it gets has the same nodes,
//! tiles and inactive values as the one written. [`Tree::visit`] walks a
//! tree's nodes in the same order: root entries by origin, then each node's
//! slots by index, depth first.

use crate::node::{InternalLevel, LeafLevel};
use crate::tree::RootSlot;
use crate::{Coord, Tree, Value};

/// An upper (root child) node being built.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UpperId(u32);

/// A lower node being built.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LowerId(u32);

/// A leaf being built.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LeafId(u32);

/// Why a node cannot be added.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BuildError {
    /// The root already has an entry at this origin.
    DuplicateRootEntry(Coord),
    /// The slot index is outside the node.
    SlotOutOfRange(usize),
    /// The slot already holds a child.
    SlotTaken(usize),
    /// The mask or value slice does not have the node's size.
    WrongLength,
}

impl core::fmt::Display for BuildError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            BuildError::DuplicateRootEntry(c) => write!(f, "two root entries at {c:?}"),
            BuildError::SlotOutOfRange(i) => write!(f, "slot {i} is outside the node"),
            BuildError::SlotTaken(i) => write!(f, "slot {i} already holds a child"),
            BuildError::WrongLength => write!(f, "a mask or value array has the wrong length"),
        }
    }
}

impl std::error::Error for BuildError {}

/// Builds a tree node by node, top down.
///
/// Root entries are added by origin (aligned down to the upper node size).
/// A child node is added into a slot of its parent, so its origin follows
/// from the slot and a node can never be misplaced. A node's tiles are set
/// from its value mask and values; slots that hold children keep no tile.
pub struct TreeBuilder<V: Value, const L2: u32 = 5, const L1: u32 = 4, const L0: u32 = 3> {
    tree: Tree<V, L2, L1, L0>,
}

impl<V: Value, const L2: u32, const L1: u32, const L0: u32> TreeBuilder<V, L2, L1, L0> {
    /// Upper node slots.
    pub const UPPER_SLOTS: usize = InternalLevel::<V, L2>::SIZE;
    /// Lower node slots.
    pub const LOWER_SLOTS: usize = InternalLevel::<V, L1>::SIZE;
    /// Leaf voxels.
    pub const LEAF_VOXELS: usize = LeafLevel::<V, L0>::SIZE;

    /// An empty tree of `background`.
    pub fn new(background: V) -> Self {
        Self {
            tree: Tree::new(background),
        }
    }

    fn root_key(origin: Coord) -> Coord {
        Tree::<V, L2, L1, L0>::key(origin, Tree::<V, L2, L1, L0>::UPPER_LOG2)
    }

    /// A root tile covering the upper node at `origin`.
    pub fn root_tile(&mut self, origin: Coord, value: V, active: bool) -> Result<(), BuildError> {
        let k = Self::root_key(origin);
        if self.tree.root.contains_key(&k) {
            return Err(BuildError::DuplicateRootEntry(k));
        }
        self.tree.root.insert(k, RootSlot::Tile { value, active });
        Ok(())
    }

    /// An upper node at `origin`, every slot an inactive background tile.
    pub fn upper(&mut self, origin: Coord) -> Result<UpperId, BuildError> {
        let k = Self::root_key(origin);
        if self.tree.root.contains_key(&k) {
            return Err(BuildError::DuplicateRootEntry(k));
        }
        let u = self.tree.upper.alloc(self.tree.background, false);
        self.tree.root.insert(k, RootSlot::Child(u));
        Ok(UpperId(u))
    }

    /// Sets the tiles of upper node `u`: slot `i` is `(value(i), mask bit
    /// i)`, except slots that hold children.
    pub fn upper_tiles(
        &mut self,
        u: UpperId,
        value_mask: &[u64],
        value: impl Fn(usize) -> V,
    ) -> Result<(), BuildError> {
        set_tiles(&mut self.tree.upper, u.0, value_mask, value)
    }

    /// Sets slot `slot` of upper node `u` to a tile (it must not hold a
    /// child).
    pub fn upper_tile(&mut self, u: UpperId, slot: usize, value: V, active: bool) -> Result<(), BuildError> {
        check_slot(&self.tree.upper, u.0, slot)?;
        self.tree.upper.set_tile(u.0, slot, value, active);
        Ok(())
    }

    /// A lower node in slot `slot` of upper node `u`, every slot an inactive
    /// background tile.
    pub fn lower(&mut self, u: UpperId, slot: usize) -> Result<LowerId, BuildError> {
        check_slot(&self.tree.upper, u.0, slot)?;
        let l = self.tree.lower.alloc(self.tree.background, false);
        self.tree.upper.set_child(u.0, slot, l);
        Ok(LowerId(l))
    }

    /// Sets the tiles of lower node `l`, as [`upper_tiles`](Self::upper_tiles).
    pub fn lower_tiles(
        &mut self,
        l: LowerId,
        value_mask: &[u64],
        value: impl Fn(usize) -> V,
    ) -> Result<(), BuildError> {
        set_tiles(&mut self.tree.lower, l.0, value_mask, value)
    }

    /// Sets slot `slot` of lower node `l` to a tile (it must not hold a
    /// child).
    pub fn lower_tile(&mut self, l: LowerId, slot: usize, value: V, active: bool) -> Result<(), BuildError> {
        check_slot(&self.tree.lower, l.0, slot)?;
        self.tree.lower.set_tile(l.0, slot, value, active);
        Ok(())
    }

    /// A leaf in slot `slot` of lower node `l`, every voxel the inactive
    /// background.
    pub fn leaf(&mut self, l: LowerId, slot: usize) -> Result<LeafId, BuildError> {
        check_slot(&self.tree.lower, l.0, slot)?;
        let f = self.tree.leaves.alloc(self.tree.background, false);
        self.tree.lower.set_child(l.0, slot, f);
        Ok(LeafId(f))
    }

    /// Sets the voxels of leaf `f`: voxel `i` is `(value(i), mask bit i)`.
    pub fn leaf_voxels(
        &mut self,
        f: LeafId,
        value_mask: &[u64],
        value: impl Fn(usize) -> V,
    ) -> Result<(), BuildError> {
        if value_mask.len() != LeafLevel::<V, L0>::WORDS {
            return Err(BuildError::WrongLength);
        }
        for i in 0..Self::LEAF_VOXELS {
            let on = value_mask[i / 64] >> (i % 64) & 1 != 0;
            self.tree.leaves.set(f.0, i, value(i), on);
        }
        Ok(())
    }

    /// Sets voxel `i` of leaf `f`.
    pub fn set_leaf_voxel(&mut self, f: LeafId, i: usize, value: V, active: bool) {
        self.tree.leaves.set(f.0, i, value, active);
    }

    /// The tree. Nodes are kept as built: nothing is pruned.
    pub fn finish(self) -> Tree<V, L2, L1, L0> {
        self.tree
    }
}

fn check_slot<V: Value, const LOG2: u32>(
    level: &InternalLevel<V, LOG2>,
    n: u32,
    slot: usize,
) -> Result<(), BuildError> {
    if slot >= InternalLevel::<V, LOG2>::SIZE {
        return Err(BuildError::SlotOutOfRange(slot));
    }
    if level.is_child(n, slot) {
        return Err(BuildError::SlotTaken(slot));
    }
    Ok(())
}

fn set_tiles<V: Value, const LOG2: u32>(
    level: &mut InternalLevel<V, LOG2>,
    n: u32,
    value_mask: &[u64],
    value: impl Fn(usize) -> V,
) -> Result<(), BuildError> {
    if value_mask.len() != InternalLevel::<V, LOG2>::WORDS {
        return Err(BuildError::WrongLength);
    }
    for i in 0..InternalLevel::<V, LOG2>::SIZE {
        if !level.is_child(n, i) {
            let on = value_mask[i / 64] >> (i % 64) & 1 != 0;
            level.set_tile(n, i, value(i), on);
        }
    }
    Ok(())
}

/// What [`Tree::visit`] reports, in tree order.
pub trait NodeVisitor<V> {
    /// A root tile at `origin`.
    fn root_tile(&mut self, origin: Coord, value: V, active: bool);
    /// An upper node at `origin` begins; its slots follow.
    fn upper(&mut self, origin: Coord);
    /// A lower node at `origin` begins (in its parent's slot `slot`).
    fn lower(&mut self, slot: usize, origin: Coord);
    /// Slot `slot` of the current upper (`level == 2`) or lower
    /// (`level == 1`) node is a tile.
    fn tile(&mut self, level: u32, slot: usize, value: V, active: bool);
    /// A leaf at `origin` (in its parent's slot `slot`): its active mask and
    /// its values by voxel index.
    fn leaf(&mut self, slot: usize, origin: Coord, mask: &[u64], value: &dyn Fn(usize) -> V);
}

impl<V: Value, const L2: u32, const L1: u32, const L0: u32> Tree<V, L2, L1, L0> {
    /// Walks every node: root entries by origin, then each internal node's
    /// slots by index (a tile, or the child's whole subtree), depth first.
    pub fn visit(&self, v: &mut impl NodeVisitor<V>) {
        for (&k, slot) in &self.root {
            match *slot {
                RootSlot::Tile { value, active } => v.root_tile(k, value, active),
                RootSlot::Child(u) => {
                    v.upper(k);
                    for i in 0..InternalLevel::<V, L2>::SIZE {
                        if self.upper.is_child(u, i) {
                            let l = self.upper.child(u, i);
                            let lo = Self::slot_origin(k, i, L2, L0 + L1);
                            v.lower(i, lo);
                            for j in 0..InternalLevel::<V, L1>::SIZE {
                                if self.lower.is_child(l, j) {
                                    let f = self.lower.child(l, j);
                                    let fo = Self::slot_origin(lo, j, L1, L0);
                                    v.leaf(j, fo, self.leaves.mask(f), &|n| self.leaves.value(f, n));
                                } else {
                                    let (value, active) = self.lower.tile(l, j);
                                    v.tile(1, j, value, active);
                                }
                            }
                        } else {
                            let (value, active) = self.upper.tile(u, i);
                            v.tile(2, i, value, active);
                        }
                    }
                }
            }
        }
    }
}
