// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The values a tree can hold, and how a level of leaves stores them.

use glam::{DVec3, IVec3, Vec3};
use half::f16;

/// A voxel value.
///
/// `same` is the equality pruning uses: two voxels collapse into one tile
/// only when their values are the same. For floats it compares bits, so a
/// prune never changes what a read returns (`NaN` is the same as itself,
/// `-0.0` is not the same as `0.0`); vectors compare component by component.
///
/// `Store` is how the leaves of a tree keep their values: one slot per voxel
/// ([`Dense`]) for most types, one bit per voxel ([`Bits`]) for `bool`.
pub trait Value: Copy + Default + core::fmt::Debug + Send + Sync + 'static {
    /// The storage of a level's leaf values.
    type Store: Store<Self>;

    /// Whether `self` and `other` are the same value.
    fn same(&self, other: &Self) -> bool;
}

/// The values of every leaf of one level, leaf after leaf, as one array.
///
/// Leaves hold a multiple of 64 voxels, so every range a tree passes is
/// 64-aligned and a multiple of 64 long.
pub trait Store<V>: Clone + Default + core::fmt::Debug + Send + Sync + 'static {
    /// Appends `n` slots holding `v`.
    fn grow(&mut self, n: usize, v: V);
    /// Sets `len` slots from `start` to `v`.
    fn fill(&mut self, start: usize, len: usize, v: V);
    /// The value of slot `i`.
    fn get(&self, i: usize) -> V;
    /// Sets slot `i` to `v`.
    fn set(&mut self, i: usize, v: V);
    /// `Some(v)` when the `len` slots from `start` are all the same `v`.
    fn uniform(&self, start: usize, len: usize) -> Option<V>;
    /// Bytes of heap held.
    fn heap_bytes(&self) -> usize;
}

/// One slot of `V` per voxel.
#[derive(Clone, Debug)]
pub struct Dense<V>(Vec<V>);

impl<V> Default for Dense<V> {
    fn default() -> Self {
        Self(Vec::new())
    }
}

impl<V: Value> Store<V> for Dense<V> {
    fn grow(&mut self, n: usize, v: V) {
        self.0.resize(self.0.len() + n, v);
    }

    fn fill(&mut self, start: usize, len: usize, v: V) {
        self.0[start..start + len].fill(v);
    }

    #[inline]
    fn get(&self, i: usize) -> V {
        self.0[i]
    }

    #[inline]
    fn set(&mut self, i: usize, v: V) {
        self.0[i] = v;
    }

    fn uniform(&self, start: usize, len: usize) -> Option<V> {
        let s = &self.0[start..start + len];
        let first = s[0];
        s.iter().all(|v| v.same(&first)).then_some(first)
    }

    fn heap_bytes(&self) -> usize {
        self.0.capacity() * size_of::<V>()
    }
}

/// One bit per voxel: the storage of `bool` leaves (64 bytes for a leaf of
/// 512 voxels, as the reference format stores them).
#[derive(Clone, Debug, Default)]
pub struct Bits(Vec<u64>);

impl Store<bool> for Bits {
    fn grow(&mut self, n: usize, v: bool) {
        debug_assert!(n.is_multiple_of(64));
        self.0.resize(self.0.len() + n / 64, if v { !0 } else { 0 });
    }

    fn fill(&mut self, start: usize, len: usize, v: bool) {
        debug_assert!(start.is_multiple_of(64) && len.is_multiple_of(64));
        self.0[start / 64..(start + len) / 64].fill(if v { !0 } else { 0 });
    }

    #[inline]
    fn get(&self, i: usize) -> bool {
        self.0[i / 64] >> (i % 64) & 1 != 0
    }

    #[inline]
    fn set(&mut self, i: usize, v: bool) {
        let bit = 1u64 << (i % 64);
        if v {
            self.0[i / 64] |= bit;
        } else {
            self.0[i / 64] &= !bit;
        }
    }

    fn uniform(&self, start: usize, len: usize) -> Option<bool> {
        let w = &self.0[start / 64..(start + len) / 64];
        if w.iter().all(|&x| x == 0) {
            Some(false)
        } else if w.iter().all(|&x| x == !0) {
            Some(true)
        } else {
            None
        }
    }

    fn heap_bytes(&self) -> usize {
        self.0.capacity() * 8
    }
}

/// A value-less voxel: a tree of `Mask` holds only active states (the
/// reference library's mask grid). It stores nothing per voxel.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Mask;

impl Value for Mask {
    type Store = Dense<Mask>;

    #[inline]
    fn same(&self, _: &Self) -> bool {
        true
    }
}

impl Value for bool {
    type Store = Bits;

    #[inline]
    fn same(&self, other: &Self) -> bool {
        self == other
    }
}

macro_rules! exact_value {
    ($($t:ty),*) => {$(
        impl Value for $t {
            type Store = Dense<$t>;

            #[inline]
            fn same(&self, other: &Self) -> bool {
                self == other
            }
        }
    )*};
}

exact_value!(u8, u16, u32, u64, i8, i16, i32, i64, IVec3);

macro_rules! bitwise_value {
    ($($t:ty),*) => {$(
        impl Value for $t {
            type Store = Dense<$t>;

            #[inline]
            fn same(&self, other: &Self) -> bool {
                self.to_bits() == other.to_bits()
            }
        }
    )*};
}

bitwise_value!(f16, f32, f64);

impl Value for Vec3 {
    type Store = Dense<Vec3>;

    #[inline]
    fn same(&self, other: &Self) -> bool {
        self.to_array().map(f32::to_bits) == other.to_array().map(f32::to_bits)
    }
}

impl Value for DVec3 {
    type Store = Dense<DVec3>;

    #[inline]
    fn same(&self, other: &Self) -> bool {
        self.to_array().map(f64::to_bits) == other.to_array().map(f64::to_bits)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn float_sameness_is_bitwise() {
        assert!(f32::NAN.same(&f32::NAN));
        assert!(!(-0.0f32).same(&0.0));
        assert!(1.5f64.same(&1.5));
        assert!(!f64::NAN.same(&1.0));
        assert!(f16::NAN.same(&f16::NAN));
        assert!(!f16::NEG_ZERO.same(&f16::ZERO));
    }

    #[test]
    fn vector_sameness_is_bitwise_per_component() {
        assert!(Vec3::new(f32::NAN, 1.0, 2.0).same(&Vec3::new(f32::NAN, 1.0, 2.0)));
        assert!(!Vec3::new(1.0, -0.0, 2.0).same(&Vec3::new(1.0, 0.0, 2.0)));
        assert!(!Vec3::new(1.0, 2.0, 3.0).same(&Vec3::new(1.0, 2.0, 4.0)));
        assert!(DVec3::new(0.5, f64::NAN, 2.0).same(&DVec3::new(0.5, f64::NAN, 2.0)));
        assert!(!DVec3::new(0.5, 1.0, -0.0).same(&DVec3::new(0.5, 1.0, 0.0)));
        assert!(!IVec3::new(1, 2, 3).same(&IVec3::new(1, 2, 4)));
    }

    #[test]
    fn bits_store_one_bit_per_slot() {
        let mut b = Bits::default();
        b.grow(128, false);
        assert_eq!(b.0.len(), 2);
        b.set(65, true);
        assert!(b.get(65) && !b.get(64) && !b.get(1));
        assert_eq!(b.uniform(0, 64), Some(false));
        assert_eq!(b.uniform(64, 64), None);
        b.fill(64, 64, true);
        assert_eq!(b.uniform(64, 64), Some(true));
        b.set(127, false);
        assert!(!b.get(127) && b.get(126));
        assert_eq!(b.uniform(64, 64), None);
    }
}
