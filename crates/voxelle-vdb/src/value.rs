// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The value types as the format stores them, and the reading of a node's
//! value array: its mask compression, half floats and zip or Blosc chunks.

use glam::{DVec3, IVec3, Vec3};
use half::f16;
use voxelle::Value;

use crate::blosc;
use crate::error::{Error, Result, corrupt};
use crate::source::Source;

pub(crate) const COMPRESS_ZIP: u32 = 0x1;
pub(crate) const COMPRESS_ACTIVE_MASK: u32 = 0x2;
pub(crate) const COMPRESS_BLOSC: u32 = 0x4;

/// A value type as stored: its byte size, its half-float form if it has
/// one, and its negation (for level-set inactive values).
pub(crate) trait FileValue: Value {
    /// Bytes of one value at full precision.
    const SIZE: usize;
    /// Bytes of one value saved as half floats, for the real types.
    const HALF_SIZE: Option<usize>;
    fn from_le(b: &[u8]) -> Self;
    fn from_half_le(_b: &[u8]) -> Self {
        unreachable!("only the real types have a half form")
    }
    /// The reference library's `negative()`: `-v`, `!v` for `bool`.
    fn negative(self) -> Self;
}

fn f32le(b: &[u8]) -> f32 {
    f32::from_le_bytes(b[..4].try_into().expect("4 bytes"))
}
fn f64le(b: &[u8]) -> f64 {
    f64::from_le_bytes(b[..8].try_into().expect("8 bytes"))
}
fn i32le(b: &[u8]) -> i32 {
    i32::from_le_bytes(b[..4].try_into().expect("4 bytes"))
}
fn h(b: &[u8]) -> f16 {
    f16::from_le_bytes([b[0], b[1]])
}

impl FileValue for f32 {
    const SIZE: usize = 4;
    const HALF_SIZE: Option<usize> = Some(2);
    fn from_le(b: &[u8]) -> Self {
        f32le(b)
    }
    fn from_half_le(b: &[u8]) -> Self {
        h(b).to_f32()
    }
    fn negative(self) -> Self {
        -self
    }
}

impl FileValue for f64 {
    const SIZE: usize = 8;
    const HALF_SIZE: Option<usize> = Some(2);
    fn from_le(b: &[u8]) -> Self {
        f64le(b)
    }
    fn from_half_le(b: &[u8]) -> Self {
        h(b).to_f64()
    }
    fn negative(self) -> Self {
        -self
    }
}

impl FileValue for f16 {
    const SIZE: usize = 2;
    const HALF_SIZE: Option<usize> = None;
    fn from_le(b: &[u8]) -> Self {
        h(b)
    }
    fn negative(self) -> Self {
        -self
    }
}

impl FileValue for i32 {
    const SIZE: usize = 4;
    const HALF_SIZE: Option<usize> = None;
    fn from_le(b: &[u8]) -> Self {
        i32le(b)
    }
    fn negative(self) -> Self {
        self.wrapping_neg()
    }
}

impl FileValue for i64 {
    const SIZE: usize = 8;
    const HALF_SIZE: Option<usize> = None;
    fn from_le(b: &[u8]) -> Self {
        i64::from_le_bytes(b[..8].try_into().expect("8 bytes"))
    }
    fn negative(self) -> Self {
        self.wrapping_neg()
    }
}

impl FileValue for bool {
    const SIZE: usize = 1;
    const HALF_SIZE: Option<usize> = None;
    fn from_le(b: &[u8]) -> Self {
        b[0] != 0
    }
    fn negative(self) -> Self {
        !self
    }
}

impl FileValue for Vec3 {
    const SIZE: usize = 12;
    const HALF_SIZE: Option<usize> = Some(6);
    fn from_le(b: &[u8]) -> Self {
        Vec3::new(f32le(b), f32le(&b[4..]), f32le(&b[8..]))
    }
    fn from_half_le(b: &[u8]) -> Self {
        Vec3::new(h(b).to_f32(), h(&b[2..]).to_f32(), h(&b[4..]).to_f32())
    }
    fn negative(self) -> Self {
        -self
    }
}

impl FileValue for DVec3 {
    const SIZE: usize = 24;
    const HALF_SIZE: Option<usize> = Some(6);
    fn from_le(b: &[u8]) -> Self {
        DVec3::new(f64le(b), f64le(&b[8..]), f64le(&b[16..]))
    }
    fn from_half_le(b: &[u8]) -> Self {
        DVec3::new(h(b).to_f64(), h(&b[2..]).to_f64(), h(&b[4..]).to_f64())
    }
    fn negative(self) -> Self {
        -self
    }
}

impl FileValue for IVec3 {
    const SIZE: usize = 12;
    const HALF_SIZE: Option<usize> = None;
    fn from_le(b: &[u8]) -> Self {
        IVec3::new(i32le(b), i32le(&b[4..]), i32le(&b[8..]))
    }
    fn negative(self) -> Self {
        IVec3::new(
            self.x.wrapping_neg(),
            self.y.wrapping_neg(),
            self.z.wrapping_neg(),
        )
    }
}

/// How a grid's value arrays are stored.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Coding {
    pub(crate) compression: u32,
    pub(crate) half: bool,
}

/// Reads (or, with `out == None`, skips) `bytes` bytes of value data stored
/// with `compression`: raw, or a zip or Blosc chunk prefixed by its `i64`
/// size (negative: stored raw).
fn data<R: std::io::Read + std::io::Seek>(
    src: &mut Source<R>,
    bytes: usize,
    compression: u32,
    out: Option<&mut [u8]>,
) -> Result<()> {
    if compression & (COMPRESS_BLOSC | COMPRESS_ZIP) == 0 {
        return match out {
            Some(o) => src.fill(o),
            None => src.skip(bytes as u64),
        };
    }
    let n = src.i64()?;
    if n <= 0 {
        if n.unsigned_abs() != bytes as u64 {
            return corrupt(format!("expected a {bytes}-byte chunk, got {}", n.unsigned_abs()));
        }
        return match out {
            Some(o) => src.fill(o),
            None => src.skip(bytes as u64),
        };
    }
    let Some(out) = out else {
        return src.skip(n as u64);
    };
    let chunk = src.bytes(n as u64)?;
    if compression & COMPRESS_BLOSC != 0 {
        // Exactly the expected size; an empty array is an empty frame (the
        // reference only logs a decoder result below 1).
        let got = blosc::decode(&chunk, out)?;
        if got != bytes {
            return corrupt(format!("blosc: expected {bytes} bytes, got {got}"));
        }
    } else {
        use std::io::Read;
        let mut z = flate2::read::ZlibDecoder::new(&chunk[..]);
        let mut got = 0;
        while got < out.len() {
            match z.read(&mut out[got..]) {
                Ok(0) => break,
                Ok(k) => got += k,
                Err(e) => return corrupt(format!("zip: {e}")),
            }
        }
        let mut extra = [0u8; 1];
        let more = matches!(z.read(&mut extra), Ok(k) if k > 0);
        if got != bytes || more {
            return corrupt(format!("zip: expected {bytes} bytes"));
        }
    }
    Ok(())
}

/// The bits of `mask` that are on.
fn count_on(mask: &[u64]) -> usize {
    mask.iter().map(|w| w.count_ones() as usize).sum()
}

fn bit(mask: &[u64], i: usize) -> bool {
    mask[i / 64] >> (i % 64) & 1 != 0
}

/// Reads a node's `dest` values, as the reference library's
/// `readCompressedValues` does: a mask-compression code, up to two
/// inactive values, a selection mask, then the (active, or all) values.
/// With `out == None` the array is skipped.
pub(crate) fn values<T: FileValue, R: std::io::Read + std::io::Seek>(
    src: &mut Source<R>,
    dest: usize,
    value_mask: &[u64],
    background: T,
    coding: Coding,
    out: Option<&mut Vec<T>>,
) -> Result<()> {
    let mask_compressed = coding.compression & COMPRESS_ACTIVE_MASK != 0;
    let skip = out.is_none();
    let code = src.u8()? as i8;

    let mut inactive1 = background;
    let mut inactive0 = if code == 0 {
        background
    } else {
        background.negative()
    };
    if matches!(code, 2 | 4 | 5) {
        if skip {
            src.skip(T::SIZE as u64)?;
        } else {
            inactive0 = T::from_le(&src.bytes(T::SIZE as u64)?);
        }
        if code == 5 {
            if skip {
                src.skip(T::SIZE as u64)?;
            } else {
                inactive1 = T::from_le(&src.bytes(T::SIZE as u64)?);
            }
        }
    }
    let selection = if matches!(code, 3..=5) {
        Some(src.mask(dest / 64)?)
    } else {
        None
    };

    let count = if mask_compressed && code != 6 {
        count_on(value_mask)
    } else {
        dest
    };
    let half = match (coding.half, T::HALF_SIZE) {
        (true, Some(s)) => Some(s),
        _ => None,
    };
    let elem = half.unwrap_or(T::SIZE);
    if half.is_some() && count == 0 {
        // The reference writes nothing for an empty half-float array.
        if let Some(out) = out {
            fill_inactive(out, dest, value_mask, &[], &selection, inactive0, inactive1);
        }
        return Ok(());
    }
    let bytes = count
        .checked_mul(elem)
        .ok_or_else(|| Error::Corrupt("value array too large".into()))?;
    src.need(if coding.compression & (COMPRESS_BLOSC | COMPRESS_ZIP) != 0 {
        8
    } else {
        bytes as u64
    })?;
    let Some(out) = out else {
        return data(src, bytes, coding.compression, None);
    };
    let mut raw = vec![0u8; bytes];
    data(src, bytes, coding.compression, Some(&mut raw))?;
    let read: Vec<T> = raw
        .chunks_exact(elem)
        .map(|b| {
            if half.is_some() {
                T::from_half_le(b)
            } else {
                T::from_le(b)
            }
        })
        .collect();
    if mask_compressed && count != dest {
        fill_inactive(out, dest, value_mask, &read, &selection, inactive0, inactive1);
    } else {
        *out = read;
    }
    Ok(())
}

fn fill_inactive<T: Copy>(
    out: &mut Vec<T>,
    dest: usize,
    value_mask: &[u64],
    active: &[T],
    selection: &Option<Vec<u64>>,
    inactive0: T,
    inactive1: T,
) {
    out.clear();
    out.reserve(dest);
    let mut k = 0;
    for i in 0..dest {
        if bit(value_mask, i) {
            out.push(active[k]);
            k += 1;
        } else if selection.as_ref().is_some_and(|s| bit(s, i)) {
            out.push(inactive1);
        } else {
            out.push(inactive0);
        }
    }
}
