//! `sce_sys/package/head.bin`: the package header the system's installer
//! checks in an unpacked package before it promotes it. A VPK has none, so
//! the installer answers `0x8010011c` until one is written beside the files.
//!
//! This is VitaShell's `makeHeadBin` and `fpkg_hmac`
//! (Copyright (C) 2015-2018, TheFloW, GPL-3.0-or-later), ported from the
//! updater's `main.c`, with the header template in `updater/head.bin` (also
//! from VitaShell) and a SHA-1 (FIPS 180-4) of its own. Because of it the
//! Retro Shelf build is distributed under the GPL-3.0 (see the README).

use std::fs;

/// The 1072-byte template; the title id and three HMACs are filled in.
const TEMPLATE: &[u8] = include_bytes!("../../../updater/head.bin");

/// SHA-1 of `data`.
fn sha1(data: &[u8]) -> [u8; 20] {
    let mut state: [u32; 5] = [0x6745_2301, 0xEFCD_AB89, 0x98BA_DCFE, 0x1032_5476, 0xC3D2_E1F0];
    let mut message = data.to_vec();
    message.push(0x80);
    while message.len() % 64 != 56 {
        message.push(0);
    }
    message.extend_from_slice(&((data.len() as u64) * 8).to_be_bytes());
    for block in message.chunks(64) {
        let mut w = [0u32; 80];
        for (i, word) in block.chunks(4).enumerate() {
            w[i] = u32::from_be_bytes([word[0], word[1], word[2], word[3]]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = state;
        for (i, word) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | (!b & d), 0x5A82_7999),
                20..=39 => (b ^ c ^ d, 0x6ED9_EBA1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDC),
                _ => (b ^ c ^ d, 0xCA62_C1D6),
            };
            let next = a.rotate_left(5).wrapping_add(f).wrapping_add(e).wrapping_add(k).wrapping_add(*word);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = next;
        }
        for (slot, value) in state.iter_mut().zip([a, b, c, d, e]) {
            *slot = slot.wrapping_add(value);
        }
    }
    let mut out = [0u8; 20];
    for (i, word) in state.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

/// VitaShell's `fpkg_hmac`: 16 bytes from two SHA-1 passes.
fn fpkg_hmac(data: &[u8]) -> [u8; 16] {
    let first = sha1(data);
    let mut buf = [0u8; 64];
    buf[0..8].copy_from_slice(&first[4..12]);
    buf[8..16].copy_from_slice(&first[4..12]);
    buf[16..20].copy_from_slice(&first[12..16]);
    buf[20] = first[16];
    buf[21] = first[1];
    buf[22] = first[2];
    buf[23] = first[3];
    let (head, tail) = buf.split_at_mut(24);
    tail[..8].copy_from_slice(&head[16..24]);
    let second = sha1(&buf);
    let mut out = [0u8; 16];
    out.copy_from_slice(&second[..16]);
    out
}

fn be32(bytes: &[u8], at: usize) -> Result<usize, String> {
    bytes.get(at..at + 4).map(|word| u32::from_be_bytes([word[0], word[1], word[2], word[3]]) as usize).ok_or_else(|| String::from("head.bin template"))
}

/// The header for `title_id`.
pub fn make(title_id: &str) -> Result<Vec<u8>, String> {
    let mut head = TEMPLATE.to_vec();
    let content_id = format!("EP9000-{title_id}_00-0000000000000000");
    // strncpy(&head[0x30], content_id, 48): the rest of the 48 bytes is zero.
    let name = content_id.as_bytes();
    for i in 0..48 {
        *head.get_mut(0x30 + i).ok_or("head.bin template")? = name.get(i).copied().unwrap_or(0);
    }
    let fits = |head: &[u8], from: usize, to: usize, out: usize| from <= to && to <= head.len() && out + 16 <= head.len();
    let len = be32(&head, 0xD0)?;
    if !fits(&head, 0, len, len) {
        return Err(String::from("head.bin template"));
    }
    let hmac = fpkg_hmac(&head[..len]);
    head[len..len + 16].copy_from_slice(&hmac);

    let (off, len, out) = (be32(&head, 0x8)?, be32(&head, 0x10)?, be32(&head, 0xD4)?);
    let end = (off + len).checked_sub(64).ok_or("head.bin template")?;
    if !fits(&head, off, end, out) {
        return Err(String::from("head.bin template"));
    }
    let hmac = fpkg_hmac(&head[off..end]);
    head[out..out + 16].copy_from_slice(&hmac);

    let len = be32(&head, 0xE8)?;
    if !fits(&head, 0, len, len) {
        return Err(String::from("head.bin template"));
    }
    let hmac = fpkg_hmac(&head[..len]);
    head[len..len + 16].copy_from_slice(&hmac);
    Ok(head)
}

/// Write `sce_sys/package/head.bin` into the unpacked package at `dir`.
pub fn write(dir: &str, title_id: &str) -> Result<(), String> {
    let head = make(title_id)?;
    let folder = format!("{dir}/sce_sys/package");
    fs::create_dir_all(&folder).map_err(|_| String::from("mkdir head.bin"))?;
    let path = format!("{folder}/head.bin");
    let _ = fs::remove_file(&path);
    fs::write(&path, head).map_err(|_| String::from("write head.bin"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    #[test]
    fn sha1_matches_the_standard_vectors() {
        assert_eq!(hex(&sha1(b"")), "da39a3ee5e6b4b0d3255bfef95601890afd80709");
        assert_eq!(hex(&sha1(b"abc")), "a9993e364706816aba3e25717850c26c9cd0d89d");
        assert_eq!(hex(&sha1(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq")), "84983e441c3bd26ebaae4aa1f95129e5e54670f1");
        assert_eq!(hex(&sha1(&vec![b'a'; 1000])), "291e9a6c66994949b57ba5e650361e98fc36b1ba");
    }

    #[test]
    fn the_header_carries_the_title_id_and_keeps_the_template_size() {
        let head = make("TESTID001").unwrap();
        assert_eq!(head.len(), TEMPLATE.len());
        assert_eq!(&head[0x30..0x30 + 35], b"EP9000-TESTID001_00-000000000000000");
        assert_ne!(head, make("OTHERID01").unwrap());
        // The same input gives the same header.
        assert_eq!(head, make("TESTID001").unwrap());
    }
}
