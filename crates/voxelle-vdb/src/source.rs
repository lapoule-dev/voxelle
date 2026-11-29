// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! A positioned source that knows its length, so that no count read from
//! the file can make the reader allocate or seek past the end.

use std::io::{Read, Seek, SeekFrom};

use crate::error::{Error, Result};

pub(crate) struct Source<R> {
    inner: R,
    pos: u64,
    len: u64,
}

impl<R: Read + Seek> Source<R> {
    pub(crate) fn new(mut inner: R) -> Result<Self> {
        let pos = inner.stream_position()?;
        let len = inner.seek(SeekFrom::End(0))?;
        inner.seek(SeekFrom::Start(pos))?;
        Ok(Self { inner, pos, len })
    }

    pub(crate) fn pos(&self) -> u64 {
        self.pos
    }

    pub(crate) fn remaining(&self) -> u64 {
        self.len.saturating_sub(self.pos)
    }

    /// Fails unless `n` more bytes are there.
    pub(crate) fn need(&self, n: u64) -> Result<()> {
        if n > self.remaining() {
            return Err(Error::Truncated { at: self.len });
        }
        Ok(())
    }

    pub(crate) fn seek_to(&mut self, at: u64) -> Result<()> {
        if at > self.len {
            return Err(Error::Truncated { at: self.len });
        }
        self.inner.seek(SeekFrom::Start(at))?;
        self.pos = at;
        Ok(())
    }

    pub(crate) fn skip(&mut self, n: u64) -> Result<()> {
        self.need(n)?;
        self.seek_to(self.pos + n)
    }

    pub(crate) fn fill(&mut self, buf: &mut [u8]) -> Result<()> {
        self.need(buf.len() as u64)?;
        self.inner.read_exact(buf)?;
        self.pos += buf.len() as u64;
        Ok(())
    }

    /// `n` bytes, `n` checked against what is left.
    pub(crate) fn bytes(&mut self, n: u64) -> Result<Vec<u8>> {
        self.need(n)?;
        let mut v = vec![0; n as usize];
        self.fill(&mut v)?;
        Ok(v)
    }

    pub(crate) fn array<const N: usize>(&mut self) -> Result<[u8; N]> {
        let mut b = [0; N];
        self.fill(&mut b)?;
        Ok(b)
    }

    pub(crate) fn u8(&mut self) -> Result<u8> {
        Ok(self.array::<1>()?[0])
    }

    pub(crate) fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.array()?))
    }

    pub(crate) fn i32(&mut self) -> Result<i32> {
        Ok(i32::from_le_bytes(self.array()?))
    }

    pub(crate) fn i64(&mut self) -> Result<i64> {
        Ok(i64::from_le_bytes(self.array()?))
    }

    pub(crate) fn f64(&mut self) -> Result<f64> {
        Ok(f64::from_le_bytes(self.array()?))
    }

    /// A string: a `u32` byte count, then the bytes (not necessarily UTF-8;
    /// invalid sequences are replaced).
    pub(crate) fn string(&mut self) -> Result<String> {
        let n = self.u32()?;
        let b = self.bytes(u64::from(n))?;
        Ok(String::from_utf8(b).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned()))
    }

    /// `words` little-endian `u64` mask words.
    pub(crate) fn mask(&mut self, words: usize) -> Result<Vec<u64>> {
        let b = self.bytes(words as u64 * 8)?;
        Ok(b.as_chunks::<8>()
            .0
            .iter()
            .map(|c| u64::from_le_bytes(*c))
            .collect())
    }
}
