// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! A decoder of Blosc-1 frames with LZ4 blocks, the frames `.vdb` files
//! carry when written with Blosc compression.
//!
//! A frame is a 16-byte header, then one start offset per block, then the
//! blocks. Header bytes:
//!
//! | byte | |
//! |---|---|
//! | 0 | format version, 2 |
//! | 1 | compressor format version, 1 for LZ4 |
//! | 2 | flags: 0x1 byte shuffle, 0x2 stored uncompressed, 0x4 bit shuffle, 0x10 blocks not split, bits 5–7 the compressor (1 = LZ4) |
//! | 3 | type size, the shuffle's element size |
//! | 4–7 | uncompressed size |
//! | 8–11 | block size |
//! | 12–15 | frame size |
//!
//! A block (except a short last one) may be split into `typesize` streams,
//! each prefixed by its compressed size; a stream whose compressed size
//! equals its length is stored as is. After decompression a shuffled block
//! is unshuffled: byte `j` of element `i` comes from position
//! `j * elements + i`.
//!
//! Every count and offset is checked against the frame and the output, so a
//! damaged frame is an error, never an out-of-bounds access.

use crate::error::{Error, Result, corrupt};

const HEADER: usize = 16;
const MIN_BUFFERSIZE: usize = 128;
const MAX_SPLITS: usize = 16;

const DOSHUFFLE: u8 = 0x1;
const MEMCPYED: u8 = 0x2;
const DOBITSHUFFLE: u8 = 0x4;
const FUTURE: u8 = 0x8;
const DONT_SPLIT: u8 = 0x10;

const FORMAT_LZ4: u8 = 1;
const FORMAT_BLOSCLZ: u8 = 0;

fn le32(b: &[u8], at: usize) -> Result<i32> {
    match b.get(at..at + 4) {
        Some(s) => Ok(i32::from_le_bytes(s.try_into().expect("4 bytes"))),
        None => corrupt("blosc: offset past the frame"),
    }
}

/// Decodes `frame` into `out`; returns the decoded byte count (0 for a
/// frame of an empty buffer).
pub(crate) fn decode(frame: &[u8], out: &mut [u8]) -> Result<usize> {
    if frame.len() < HEADER {
        return corrupt("blosc: frame shorter than its header");
    }
    let version = frame[0];
    let compversion = frame[1];
    let flags = frame[2];
    let typesize = usize::from(frame[3]);
    let sourcesize = le32(frame, 4)?;
    let blocksize = le32(frame, 8)?;
    let compressedsize = le32(frame, 12)?;

    if sourcesize == 0 {
        return Ok(0);
    }
    if blocksize <= 0 || blocksize as usize > out.len() || typesize == 0 {
        return corrupt("blosc: bad block or type size");
    }
    if version != 2 || flags & FUTURE != 0 {
        return Err(Error::Unsupported(format!(
            "blosc frame version {version}, flags {flags:#x}"
        )));
    }
    if sourcesize < 0 || sourcesize as usize > out.len() {
        return corrupt("blosc: frame larger than the expected buffer");
    }
    if compressedsize < HEADER as i32 || compressedsize as usize > frame.len() {
        return corrupt("blosc: frame size disagrees with the chunk");
    }
    let (sourcesize, blocksize, csize) = (sourcesize as usize, blocksize as usize, compressedsize as usize);
    let frame = &frame[..csize];
    let leftover = sourcesize % blocksize;
    let nblocks = sourcesize / blocksize + usize::from(leftover > 0);

    if flags & MEMCPYED != 0 {
        if sourcesize + HEADER != csize {
            return corrupt("blosc: stored frame of the wrong size");
        }
        out[..sourcesize].copy_from_slice(&frame[HEADER..HEADER + sourcesize]);
        return Ok(sourcesize);
    }
    if flags & DOBITSHUFFLE != 0 {
        return Err(Error::Unsupported("blosc bit shuffle".into()));
    }
    match (flags & 0xe0) >> 5 {
        FORMAT_LZ4 if compversion == 1 => {}
        FORMAT_BLOSCLZ => return Err(Error::Unsupported("blosc frames compressed with BloscLZ".into())),
        c => {
            return Err(Error::Unsupported(format!(
                "blosc compressor {c} version {compversion}"
            )));
        }
    }
    if nblocks > (csize - HEADER) / 4 {
        return corrupt("blosc: too many blocks for the frame");
    }

    let shuffle = flags & DOSHUFFLE != 0 && typesize > 1;
    let mut tmp = vec![0u8; blocksize];
    let mut total = 0;
    for j in 0..nblocks {
        let last_short = j == nblocks - 1 && leftover > 0;
        let bsize = if last_short { leftover } else { blocksize };
        let start = le32(frame, HEADER + 4 * j)?;
        let dest = &mut out[j * blocksize..j * blocksize + bsize];
        let split = flags & DONT_SPLIT == 0
            && typesize <= MAX_SPLITS
            && blocksize / typesize >= MIN_BUFFERSIZE
            && !last_short;
        let nsplits = if split { typesize } else { 1 };
        let neblock = bsize / nsplits;

        let target: &mut [u8] = if shuffle { &mut tmp[..bsize] } else { dest };
        let mut src = start;
        for s in 0..nsplits {
            if src < 0 || src as usize > csize - 4 {
                return corrupt("blosc: stream offset outside the frame");
            }
            let cbytes = le32(frame, src as usize)?;
            src += 4;
            if cbytes < 0 || cbytes as usize > csize - src as usize {
                return corrupt("blosc: stream larger than the frame");
            }
            let input = &frame[src as usize..src as usize + cbytes as usize];
            let piece = &mut target[s * neblock..(s + 1) * neblock];
            if cbytes as usize == neblock {
                piece.copy_from_slice(input);
            } else {
                match lz4_flex::block::decompress_into(input, piece) {
                    Ok(n) if n == neblock => {}
                    _ => return corrupt("blosc: an LZ4 stream does not decode to its length"),
                }
            }
            src += cbytes;
        }
        if shuffle {
            unshuffle(typesize, &tmp[..bsize], dest);
        }
        total += bsize;
    }
    Ok(total)
}

/// Undoes the byte shuffle of one block.
fn unshuffle(typesize: usize, src: &[u8], dest: &mut [u8]) {
    let n = src.len();
    let elements = n / typesize;
    for i in 0..elements {
        for j in 0..typesize {
            dest[i * typesize + j] = src[j * elements + i];
        }
    }
    let rem = n % typesize;
    dest[n - rem..].copy_from_slice(&src[n - rem..]);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shuffle(typesize: usize, src: &[u8]) -> Vec<u8> {
        let n = src.len();
        let elements = n / typesize;
        let mut d = src.to_vec();
        for j in 0..typesize {
            for i in 0..elements {
                d[j * elements + i] = src[i * typesize + j];
            }
        }
        d
    }

    /// A frame built the way the format describes, for the cases the
    /// reference writer does not produce (several blocks, a short last
    /// block, unsplit and stored streams).
    fn frame(data: &[u8], typesize: usize, blocksize: usize, flags: u8, raw_streams: bool) -> Vec<u8> {
        let leftover = data.len() % blocksize;
        let nblocks = data.len() / blocksize + usize::from(leftover > 0);
        let mut body = Vec::new();
        let mut starts = Vec::new();
        let base = HEADER + 4 * nblocks;
        for j in 0..nblocks {
            let last_short = j == nblocks - 1 && leftover > 0;
            let b = &data[j * blocksize..(j * blocksize + blocksize).min(data.len())];
            let b = if flags & DOSHUFFLE != 0 && typesize > 1 {
                shuffle(typesize, b)
            } else {
                b.to_vec()
            };
            let split = flags & DONT_SPLIT == 0
                && typesize <= MAX_SPLITS
                && blocksize / typesize >= MIN_BUFFERSIZE
                && !last_short;
            let nsplits = if split { typesize } else { 1 };
            let ne = b.len() / nsplits;
            starts.push((base + body.len()) as i32);
            for s in 0..nsplits {
                let piece = &b[s * ne..(s + 1) * ne];
                let c = if raw_streams {
                    piece.to_vec()
                } else {
                    lz4_flex::block::compress(piece)
                };
                body.extend_from_slice(&(c.len() as i32).to_le_bytes());
                body.extend_from_slice(&c);
            }
        }
        let mut f = vec![2, 1, flags | (FORMAT_LZ4 << 5), typesize as u8];
        f.extend_from_slice(&(data.len() as i32).to_le_bytes());
        f.extend_from_slice(&(blocksize as i32).to_le_bytes());
        f.extend_from_slice(&((base + body.len()) as i32).to_le_bytes());
        for s in starts {
            f.extend_from_slice(&s.to_le_bytes());
        }
        f.extend_from_slice(&body);
        f
    }

    fn data(n: usize) -> Vec<u8> {
        (0..n).map(|i| ((i * 7) % 13 + (i / 64) % 5) as u8).collect()
    }

    #[test]
    fn frames_of_every_layout_decode_to_their_data() {
        for (n, typesize, blocksize, flags, raw) in [
            (2048, 4, 2048, DOSHUFFLE, false), // one split, shuffled block
            (2048, 4, 2048, DOSHUFFLE, true),  // streams stored as is
            (3070, 4, 1024, DOSHUFFLE, false), // a short last block, unsplit
            (4096, 4, 4096, DOSHUFFLE | DONT_SPLIT, false),
            (1000, 1, 1000, DOSHUFFLE, false), // typesize 1: no shuffle
            (512, 4, 512, 0, false),           // too small to split
            (3078, 6, 3072, DOSHUFFLE, false), // a 6-byte element and a remainder
        ] {
            let d = data(n);
            let f = frame(&d, typesize, blocksize, flags, raw);
            let mut out = vec![0; n];
            assert_eq!(
                decode(&f, &mut out).unwrap(),
                n,
                "{n} {typesize} {blocksize} {flags:#x}"
            );
            assert_eq!(out, d, "{n} {typesize} {blocksize} {flags:#x}");
        }
    }

    #[test]
    fn a_stored_frame_is_copied() {
        let d = data(300);
        let mut f = vec![2, 1, MEMCPYED, 4];
        f.extend_from_slice(&300i32.to_le_bytes());
        f.extend_from_slice(&300i32.to_le_bytes());
        f.extend_from_slice(&316i32.to_le_bytes());
        f.extend_from_slice(&d);
        let mut out = vec![0; 300];
        assert_eq!(decode(&f, &mut out).unwrap(), 300);
        assert_eq!(out, d);
    }

    #[test]
    fn damaged_frames_are_errors() {
        let d = data(2048);
        let good = frame(&d, 4, 2048, DOSHUFFLE, false);
        let mut out = vec![0; 2048];
        for cut in [0, 15, 16, 20, good.len() - 1] {
            assert!(decode(&good[..cut], &mut out).is_err(), "cut at {cut}");
        }
        let mut small = vec![0; 2047];
        assert!(decode(&good, &mut small).is_err(), "output too small");
        for (at, b) in [
            (0, 3u8),
            (2, 0x04 | (FORMAT_LZ4 << 5)),
            (2, DOSHUFFLE),
            (16, 0xff),
        ] {
            let mut f = good.clone();
            f[at] = b;
            assert!(decode(&f, &mut out).is_err(), "byte {at} = {b:#x}");
        }
    }
}
