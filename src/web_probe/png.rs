//! A tiny PNG writer for solid-color test patches, with the `cICP` tag.
//!
//! `cICP` ("coding-independent code points", the same numbers video uses)
//! tells the browser the image's primaries and transfer function. With
//! BT.2020 primaries and the PQ transfer, a 16-bit PNG asks for an absolute
//! luminance, which is how a web page can request "exactly 400 cd/m²".
//! An image with no tag at all must be shown as sRGB.

/// Color primaries code points (ITU-T H.273).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Primaries {
    Bt709 = 1,
    Bt2020 = 9,
    DisplayP3 = 12,
}

/// Transfer function code points (ITU-T H.273).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transfer {
    Srgb = 13,
    Pq = 16,
    Hlg = 18,
}

/// A solid 16-bit RGB image, `size`×`size`, optionally tagged.
pub fn solid16(rgb: [u16; 3], size: u32, tag: Option<(Primaries, Transfer)>) -> Vec<u8> {
    let pixel: Vec<u8> = rgb.iter().flat_map(|v| v.to_be_bytes()).collect();
    encode(size, 16, &pixel, tag)
}

/// A solid 8-bit RGB image, `size`×`size`, optionally tagged.
pub fn solid8(rgb: [u8; 3], size: u32, tag: Option<(Primaries, Transfer)>) -> Vec<u8> {
    encode(size, 8, &rgb, tag)
}

fn encode(size: u32, depth: u8, pixel: &[u8], tag: Option<(Primaries, Transfer)>) -> Vec<u8> {
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&size.to_be_bytes());
    ihdr.extend_from_slice(&size.to_be_bytes());
    ihdr.extend_from_slice(&[depth, 2, 0, 0, 0]); // truecolor, deflate, no filter, no interlace
    chunk(&mut out, b"IHDR", &ihdr);
    if let Some((p, t)) = tag {
        // Matrix 0 (RGB, no YCbCr) and full range.
        chunk(&mut out, b"cICP", &[p as u8, t as u8, 0, 1]);
    }
    // Each row: filter type 0 (none), then the pixels.
    let row: Vec<u8> = std::iter::once(0).chain(pixel.repeat(size as usize)).collect();
    let raw = row.repeat(size as usize);
    chunk(&mut out, b"IDAT", &zlib_stored(&raw));
    chunk(&mut out, b"IEND", &[]);
    out
}

fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    let start = out.len();
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let crc = crc32(&out[start..]);
    out.extend_from_slice(&crc.to_be_bytes());
}

/// A zlib stream of uncompressed ("stored") deflate blocks. Patches are tiny,
/// so compression isn't worth a dependency.
fn zlib_stored(data: &[u8]) -> Vec<u8> {
    let mut out = vec![0x78, 0x01];
    let mut blocks = data.chunks(65_535).peekable();
    if blocks.peek().is_none() {
        out.extend_from_slice(&[1, 0, 0, 0xff, 0xff]);
    }
    while let Some(block) = blocks.next() {
        out.push(u8::from(blocks.peek().is_none()));
        let len = block.len() as u16;
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&(!len).to_le_bytes());
        out.extend_from_slice(block);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for &byte in data {
        a = (a + u32::from(byte)) % 65_521;
        b = (b + a) % 65_521;
    }
    out.extend_from_slice(&((b << 16) | a).to_be_bytes());
    out
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xedb8_8320 } else { crc >> 1 };
        }
    }
    !crc
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_with_the_image_crate() {
        let png = solid16([1000, 30000, 65535], 4, Some((Primaries::Bt2020, Transfer::Pq)));
        let img = image::load_from_memory_with_format(&png, image::ImageFormat::Png).unwrap().to_rgb16();
        assert_eq!(img.dimensions(), (4, 4));
        assert_eq!(img.get_pixel(3, 3).0, [1000, 30000, 65535]);
        let png = solid8([1, 2, 3], 300, None); // more than one stored block
        let img = image::load_from_memory_with_format(&png, image::ImageFormat::Png).unwrap().to_rgb8();
        assert_eq!(img.get_pixel(299, 299).0, [1, 2, 3]);
    }

    #[test]
    fn crc_matches_the_reference() {
        assert_eq!(crc32(b"IEND"), 0xae42_6082);
    }
}
