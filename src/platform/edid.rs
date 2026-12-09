//! The color description a display reports about itself, in its EDID.
//!
//! Every monitor sends a 128-byte EDID block over the cable (DDC). Bytes
//! 25–34 hold the CIE xy chromaticity of its red, green and blue primaries
//! and its white point, each as a 10-bit fraction. That is all the color
//! information a plain SDR display gives: no tone curve beyond one gamma
//! number, no per-unit measurement. The values are typed in by the
//! manufacturer, often copied from the panel maker's datasheet, sometimes
//! from a different model, and occasionally wrong.
//!
//! With no profile installed, Windows Auto Color Management takes the
//! display's primaries from here.

use crate::color::xyz::Xy;

/// The color fields of an EDID base block.
#[derive(Debug, Clone, PartialEq)]
pub struct EdidColor {
    /// Three-letter manufacturer ID, e.g. "SAM".
    pub manufacturer: String,
    pub product_code: u16,
    /// Monitor name from the display descriptors, if present.
    pub name: Option<String>,
    pub red: Xy,
    pub green: Xy,
    pub blue: Xy,
    pub white: Xy,
    /// The single "display gamma" number, if given.
    pub gamma: Option<f64>,
}

impl EdidColor {
    /// True if the listed green is bluer than the listed blue: a known
    /// manufacturing mistake where the two are swapped.
    pub fn green_blue_swapped(&self) -> bool {
        self.green.y < self.blue.y
    }

    /// A display name for the UI: the EDID's name or manufacturer + code.
    pub fn label(&self) -> String {
        self.name
            .clone()
            .unwrap_or_else(|| format!("{}{:04X}", self.manufacturer, self.product_code))
    }
}

/// Parse an EDID. `None` if the header or checksum is wrong.
pub fn parse(bytes: &[u8]) -> Option<EdidColor> {
    const HEADER: [u8; 8] = [0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x00];
    let block = bytes.get(..128)?;
    if block[..8] != HEADER || block.iter().fold(0u8, |a, b| a.wrapping_add(*b)) != 0 {
        return None;
    }

    let id = u16::from_be_bytes([block[8], block[9]]);
    let letter = |shift: u16| char::from(b'A' - 1 + ((id >> shift) & 0x1F) as u8);
    let manufacturer: String = [letter(10), letter(5), letter(0)].iter().collect();
    let product_code = u16::from_le_bytes([block[10], block[11]]);

    // Each coordinate: 8 high bits in its own byte, 2 low bits packed in 25/26.
    let (lo_rg, lo_bw) = (block[25], block[26]);
    let coord = |high: u8, low_bits: u8, shift: u8| {
        f64::from((u16::from(high) << 2) | u16::from((low_bits >> shift) & 0b11)) / 1024.0
    };
    let red = Xy::new(coord(block[27], lo_rg, 6), coord(block[28], lo_rg, 4));
    let green = Xy::new(coord(block[29], lo_rg, 2), coord(block[30], lo_rg, 0));
    let blue = Xy::new(coord(block[31], lo_bw, 6), coord(block[32], lo_bw, 4));
    let white = Xy::new(coord(block[33], lo_bw, 2), coord(block[34], lo_bw, 0));
    let gamma = (block[23] != 0xFF).then(|| (f64::from(block[23]) + 100.0) / 100.0);

    // Display descriptors at 54, 72, 90, 108; tag 0xFC is the monitor name.
    let name = (0..4).map(|i| &block[54 + 18 * i..72 + 18 * i]).find_map(|d| {
        (d[0] == 0 && d[1] == 0 && d[3] == 0xFC).then(|| {
            let text: String = d[5..].iter().take_while(|&&c| c != 0x0A).map(|&c| char::from(c)).collect();
            text.trim().to_owned()
        })
    });

    Some(EdidColor {
        manufacturer,
        product_code,
        name: name.filter(|n| !n.is_empty()),
        red,
        green,
        blue,
        white,
        gamma,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Build a minimal valid EDID with the given 10-bit chromaticities.
    fn edid(coords: [u16; 8], name: &str) -> Vec<u8> {
        let mut b = vec![0u8; 128];
        b[..8].copy_from_slice(&[0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x00]);
        // "SAM" = S(19) A(1) M(13)
        let id: u16 = (19 << 10) | (1 << 5) | 13;
        b[8..10].copy_from_slice(&id.to_be_bytes());
        b[10..12].copy_from_slice(&0x0526u16.to_le_bytes());
        b[23] = 120; // gamma 2.2
        let lo = |i: usize| (coords[i] & 0b11) as u8;
        b[25] = (lo(0) << 6) | (lo(1) << 4) | (lo(2) << 2) | lo(3);
        b[26] = (lo(4) << 6) | (lo(5) << 4) | (lo(6) << 2) | lo(7);
        for (i, c) in coords.iter().enumerate() {
            b[27 + i] = (c >> 2) as u8;
        }
        b[54..59].copy_from_slice(&[0, 0, 0, 0xFC, 0]);
        let mut text = name.as_bytes().to_vec();
        text.push(0x0A);
        b[59..59 + text.len()].copy_from_slice(&text);
        let sum = b[..127].iter().fold(0u8, |a, x| a.wrapping_add(*x));
        b[127] = 0u8.wrapping_sub(sum);
        b
    }

    #[test]
    fn reads_chromaticities_and_name() {
        // sRGB-ish: R .640,.330 G .300,.600 B .150,.060 W .3125,.3291
        let bytes = edid([655, 338, 307, 614, 154, 61, 320, 337], "SyncMaster");
        let e = parse(&bytes).unwrap();
        assert_eq!(e.manufacturer, "SAM");
        assert_eq!(e.product_code, 0x0526);
        assert_eq!(e.name.as_deref(), Some("SyncMaster"));
        assert!((e.red.x - 655.0 / 1024.0).abs() < 1e-12);
        assert!((e.white.y - 337.0 / 1024.0).abs() < 1e-12);
        assert_eq!(e.gamma, Some(2.2));
        assert!(!e.green_blue_swapped());
    }

    #[test]
    fn detects_swapped_green_and_blue() {
        let bytes = edid([655, 338, 154, 61, 307, 614, 320, 337], "x");
        assert!(parse(&bytes).unwrap().green_blue_swapped());
    }

    #[test]
    fn rejects_bad_checksum() {
        let mut bytes = edid([655, 338, 307, 614, 154, 61, 320, 337], "x");
        bytes[127] ^= 1;
        assert!(parse(&bytes).is_none());
    }
}
