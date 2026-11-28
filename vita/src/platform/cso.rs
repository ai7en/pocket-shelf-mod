//! ISO to CSO: a PSP disc image compressed in blocks, the format `iso.rs`
//! reads (version 1: raw deflate, a block stored plain where deflate does not
//! make it smaller). No system calls, so its tests run on the desktop
//! (`platform-tests`).
//!
//! The image is read in batches of [`BATCH`] blocks. Each batch is deflated
//! on a few threads, since one core of the Vita's CPU takes minutes per
//! hundred megabytes, then written in order. The index is written last, over
//! the zeros that held its place. The crc32 of every block of the source is
//! kept so that the finished file can be checked against it.

use std::io::{Read, Seek, SeekFrom, Write};

use miniz_oxide::deflate::compress_to_vec;

/// A block is one sector: the size every image reader accepts.
pub const BLOCK: usize = 2048;
/// Bytes in the header (`CISO`, header size, total bytes, block size, version,
/// index shift).
const HEADER: u64 = 0x18;
/// Blocks read, deflated and written together.
const BATCH: usize = 512;
/// The most blocks an image may have: 4 GiB.
const BLOCKS_MAX: u64 = 1 << 21;
/// Stack of a deflate thread.
const WORKER_STACK: usize = 512 * 1024;
/// The top bit of an index entry marks a plain block.
const PLAIN: u32 = 0x8000_0000;

const CRC_TABLE: [u32; 256] = {
    let mut table = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        let mut crc = i as u32;
        let mut bit = 0;
        while bit < 8 {
            crc = if crc & 1 != 0 { 0xEDB8_8320 ^ (crc >> 1) } else { crc >> 1 };
            bit += 1;
        }
        table[i] = crc;
        i += 1;
    }
    table
};

/// crc32 (IEEE) of `data`.
pub fn crc32(data: &[u8]) -> u32 {
    !data.iter().fold(!0u32, |crc, byte| CRC_TABLE[((crc ^ *byte as u32) & 0xFF) as usize] ^ (crc >> 8))
}

/// The smallest index shift at which the largest possible file (every block
/// plain, padded to the alignment) still has offsets below 2 GiB, which the
/// index's 31 bits hold.
fn shift_for(total: u64, blocks: u64) -> Option<u8> {
    (0u8..=5).find(|shift| {
        let align = 1u64 << shift;
        let worst = HEADER + (blocks + 1) * 4 + total + (blocks + 1) * (align - 1);
        (worst >> shift) < PLAIN as u64
    })
}

/// Deflate `blocks`, each a whole block, on up to `threads` threads: `(plain,
/// bytes)` for each.
fn deflate(blocks: &[Vec<u8>], level: u8, threads: usize) -> Vec<(bool, Vec<u8>)> {
    let one = |block: &Vec<u8>| {
        let packed = compress_to_vec(block, level);
        if packed.len() >= block.len() {
            (true, block.clone())
        } else {
            (false, packed)
        }
    };
    if threads <= 1 || blocks.len() < 2 {
        return blocks.iter().map(one).collect();
    }
    let per_thread = blocks.len().div_ceil(threads);
    std::thread::scope(|scope| {
        // The default stack of a Vita thread is small; the host's workers
        // set theirs, and so do these.
        let handles: Vec<_> = blocks
            .chunks(per_thread)
            .map(|part| std::thread::Builder::new().stack_size(WORKER_STACK).spawn_scoped(scope, move || part.iter().map(one).collect::<Vec<_>>()))
            .collect();
        let mut out = Vec::with_capacity(blocks.len());
        for handle in handles {
            match handle.ok().and_then(|handle| handle.join().ok()) {
                Some(done) => out.extend(done),
                // A thread that did not start or died: its blocks stay out and
                // the count check in `compress_shifted` stops the image.
                None => return Vec::new(),
            }
        }
        out
    })
}

/// Write the CSO of the `total` bytes of `input` to `output`; the crc32 of
/// each block of the source (the last one padded with zeros). `progress` gets
/// the bytes read so far and returns false to stop.
pub fn compress<R: Read, W: Write + Seek>(
    input: &mut R,
    total: u64,
    output: &mut W,
    level: u8,
    threads: usize,
    progress: &mut dyn FnMut(u64) -> bool,
) -> Result<Vec<u32>, String> {
    let blocks = total.div_ceil(BLOCK as u64);
    if blocks == 0 || blocks > BLOCKS_MAX {
        return Err(format!("isoSize {total}"));
    }
    let shift = shift_for(total, blocks).ok_or_else(|| format!("isoSize {total}"))?;
    compress_shifted(input, total, output, level, threads, progress, shift)
}

/// [`compress`] with the index shift named: blocks start at multiples of
/// `1 << shift` bytes.
pub fn compress_shifted<R: Read, W: Write + Seek>(
    input: &mut R,
    total: u64,
    output: &mut W,
    level: u8,
    threads: usize,
    progress: &mut dyn FnMut(u64) -> bool,
    shift: u8,
) -> Result<Vec<u32>, String> {
    let blocks = total.div_ceil(BLOCK as u64);
    let align = 1u64 << shift;
    let index_len = (blocks + 1) * 4;

    let mut header = Vec::with_capacity(HEADER as usize);
    header.extend_from_slice(b"CISO");
    header.extend_from_slice(&(HEADER as u32).to_le_bytes());
    header.extend_from_slice(&total.to_le_bytes());
    header.extend_from_slice(&(BLOCK as u32).to_le_bytes());
    header.extend_from_slice(&[1, shift, 0, 0]);
    output.write_all(&header).map_err(|_| String::from("writeCso"))?;
    output.write_all(&vec![0u8; index_len as usize]).map_err(|_| String::from("writeCso"))?;

    let mut position = HEADER + index_len;
    let mut index: Vec<u32> = Vec::with_capacity(blocks as usize + 1);
    let mut crcs: Vec<u32> = Vec::with_capacity(blocks as usize);
    let mut read = 0u64;
    let pad = |output: &mut W, position: &mut u64| -> Result<(), String> {
        let extra = (align - *position % align) % align;
        if extra > 0 {
            output.write_all(&vec![0u8; extra as usize]).map_err(|_| String::from("writeCso"))?;
            *position += extra;
        }
        Ok(())
    };

    while read < total {
        let mut batch: Vec<Vec<u8>> = Vec::with_capacity(BATCH);
        while batch.len() < BATCH && read < total {
            let size = (total - read).min(BLOCK as u64) as usize;
            let mut block = vec![0u8; BLOCK];
            input.read_exact(&mut block[..size]).map_err(|_| String::from("readIso"))?;
            read += size as u64;
            crcs.push(crc32(&block));
            batch.push(block);
        }
        let packed = deflate(&batch, level, threads);
        if packed.len() != batch.len() {
            return Err(String::from("deflateThread"));
        }
        for (plain, bytes) in packed {
            pad(output, &mut position)?;
            let entry = position >> shift;
            if entry >= PLAIN as u64 {
                return Err(String::from("csoTooLarge"));
            }
            index.push(entry as u32 | if plain { PLAIN } else { 0 });
            output.write_all(&bytes).map_err(|_| String::from("writeCso"))?;
            position += bytes.len() as u64;
        }
        if !progress(read) {
            return Err(String::from("cancelled"));
        }
    }
    pad(output, &mut position)?;
    index.push((position >> shift) as u32);

    output.seek(SeekFrom::Start(HEADER)).map_err(|_| String::from("writeCso"))?;
    let raw: Vec<u8> = index.iter().flat_map(|entry| entry.to_le_bytes()).collect();
    output.write_all(&raw).map_err(|_| String::from("writeCso"))?;
    output.flush().map_err(|_| String::from("writeCso"))?;
    Ok(crcs)
}

/// Check a finished image against the source's block checksums: `read_sector`
/// fills a vector with one sector of the image; `progress` gets the blocks
/// checked and returns false to stop.
pub fn verify(read_sector: &mut dyn FnMut(u32, &mut Vec<u8>) -> Result<(), String>, crcs: &[u32], progress: &mut dyn FnMut(u64) -> bool) -> Result<(), String> {
    let mut sector = Vec::with_capacity(BLOCK);
    for (number, expected) in crcs.iter().enumerate() {
        sector.clear();
        read_sector(number as u32, &mut sector)?;
        if crc32(&sector) != *expected {
            return Err(format!("verify {number}"));
        }
        if number % BATCH == BATCH - 1 && !progress(number as u64 + 1) {
            return Err(String::from("cancelled"));
        }
    }
    Ok(())
}

/// Write the `total` bytes of `image` to `output`, a chunk of sectors at a
/// time. `progress` gets the bytes written and returns false to stop.
pub fn decompress<W: Write>(image: &mut dyn super::iso::Sectors, total: u64, output: &mut W, progress: &mut dyn FnMut(u64) -> bool) -> Result<(), String> {
    const CHUNK: u64 = 256;
    let (mut done, mut first, mut buffer) = (0u64, 0u32, Vec::new());
    while done < total {
        let count = (total - done).div_ceil(BLOCK as u64).min(CHUNK) as u32;
        buffer.clear();
        image.read(first, count, &mut buffer)?;
        let take = (total - done).min(buffer.len() as u64) as usize;
        output.write_all(&buffer[..take]).map_err(|_| String::from("writeIso"))?;
        done += take as u64;
        first += count;
        if !progress(done) {
            return Err(String::from("cancelled"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc32_matches_the_standard_value() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(crc32(b""), 0);
    }

    #[test]
    fn the_shift_grows_with_the_image() {
        assert_eq!(shift_for(700 << 20, (700 << 20) / 2048), Some(0));
        assert_eq!(shift_for(1_800_000_000, 1_800_000_000 / 2048), Some(0));
        assert!(shift_for(3 << 30, (3u64 << 30) / 2048).unwrap() >= 1);
    }

    /// An image with zeros, text and noise, ending inside a block.
    fn sample(len: usize) -> Vec<u8> {
        let mut seed = 12345u32;
        (0..len)
            .map(|i| match (i / 2048) % 3 {
                0 => 0,
                1 => b"ISO9660 "[i % 8],
                _ => {
                    seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    (seed >> 24) as u8
                }
            })
            .collect()
    }

    #[test]
    fn the_image_reader_reads_back_what_was_compressed() {
        use super::super::iso::{Cso, Sectors};
        use std::io::Cursor;
        let data = sample(2048 * 300 + 700);
        for (shift, threads) in [(0u8, 1usize), (2, 3), (4, 2)] {
            let mut out = Cursor::new(Vec::new());
            let crcs = compress_shifted(&mut Cursor::new(&data), data.len() as u64, &mut out, 3, threads, &mut |_| true, shift).unwrap();
            assert_eq!(crcs.len(), 301);
            let packed = out.into_inner();
            assert!(packed.len() < data.len());
            let mut image = Cso::open(Cursor::new(packed)).unwrap();
            verify(&mut |n, sector| image.read(n, 1, sector), &crcs, &mut |_| true).unwrap();
            // The last sector is the source's tail padded with zeros.
            let mut tail = Vec::new();
            image.read(300, 1, &mut tail).unwrap();
            assert_eq!(&tail[..700], &data[2048 * 300..]);
            assert!(tail[700..].iter().all(|b| *b == 0));
        }
    }

    #[test]
    fn decompress_restores_the_image() {
        use super::super::iso::Cso;
        use std::io::Cursor;
        let data = sample(2048 * 300 + 700);
        let mut out = Cursor::new(Vec::new());
        compress(&mut Cursor::new(&data), data.len() as u64, &mut out, 1, 2, &mut |_| true).unwrap();
        let mut image = Cso::open(Cursor::new(out.into_inner())).unwrap();
        assert_eq!(image.total, data.len() as u64);
        let mut restored = Vec::new();
        let total = image.total;
        decompress(&mut image, total, &mut restored, &mut |_| true).unwrap();
        assert!(restored == data);
        let mut stopped = Vec::new();
        assert_eq!(decompress(&mut image, data.len() as u64, &mut stopped, &mut |_| false), Err(String::from("cancelled")));
    }

    #[test]
    fn verify_and_cancel_report_errors() {
        use std::io::Cursor;
        let data = sample(2048 * 10);
        let mut out = Cursor::new(Vec::new());
        assert_eq!(compress(&mut Cursor::new(&data), data.len() as u64, &mut out, 1, 1, &mut |_| false), Err(String::from("cancelled")));
        let crcs = vec![0u32; 3];
        let result = verify(&mut |_, sector| { sector.extend_from_slice(&[1u8; 2048]); Ok(()) }, &crcs, &mut |_| true);
        assert!(result.is_err());
    }
}
