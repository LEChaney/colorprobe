//! Writing an ICC display profile with a Windows `MHC2` calibration tag.
//!
//! Two layouts, both ICC version 4.3 display ("mntr") profiles:
//!
//! * [`Colorants::AdaptedToD50`]: what the ICC standard asks for. Primaries
//!   are adapted to a D50 white and `chad` records how. Every color-managed
//!   app reads this correctly, and Windows undoes the adaptation.
//! * [`Colorants::Absolute`]: like the profiles Windows' own HDR Calibration
//!   app writes, with an identity `chad` and the primaries and white as they
//!   really are. Only for profiles that no app but Windows reads: anything
//!   else would take the white for a tinted D50.
//!
//! Windows reads the chromaticities of `rXYZ`, `gXYZ`, `bXYZ` and `wtpt`,
//! the peak luminance from `lumi`, and everything in the `MHC2` tag:
//!
//! * a 3×4 matrix applied to linear CIE XYZ (the 4th column is ignored),
//! * min and max luminance (ST.2086 metadata),
//! * one lookup table per channel, applied to the signal *after* it has been
//!   encoded for the wire (sRGB in SDR, PQ in HDR), with values 0..1.
//!
//! The tone curves (`rTRC` …) are for older, ICC-aware apps; Windows'
//! own pipeline ignores them.

use super::adaptation::Method;
use super::icc::Mhc2;
use super::matrix::Mat3;
use super::xyz::Xyz;

/// The tone response written into the `rTRC`/`gTRC`/`bTRC` tags.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ToneCurve {
    /// The sRGB piecewise curve (as an ICC parametric curve).
    Srgb,
    /// A pure power law.
    Gamma(f64),
}

/// How the primaries and white are stored (see the module docs).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Colorants {
    AdaptedToD50,
    Absolute,
}

/// The ICC profile connection space white, exactly as the header states it.
pub(crate) const PCS_WHITE: Xyz = Xyz { x: 0.9642, y: 1.0, z: 0.8249 };

/// Everything a calibrated display profile contains.
#[derive(Debug, Clone, PartialEq)]
pub struct DisplayProfile {
    pub description: String,
    pub copyright: String,
    /// Real XYZ of the primaries, scaled so that their sum (white) has Y = 1.
    pub red: Xyz,
    pub green: Xyz,
    pub blue: Xyz,
    /// Real white, Y = 1.
    pub white: Xyz,
    /// Peak white luminance, cd/m².
    pub luminance: f64,
    pub tone: ToneCurve,
    pub colorants: Colorants,
    pub mhc2: Mhc2,
    /// A short `MSCA`-style note on how the profile was made (text tag).
    pub note: Option<String>,
}

impl DisplayProfile {
    /// The complete profile file.
    pub fn to_bytes(&self) -> Vec<u8> {
        let (chad, white) = match self.colorants {
            Colorants::AdaptedToD50 => (Method::Bradford.matrix(self.white, PCS_WHITE), PCS_WHITE),
            Colorants::Absolute => (Mat3::IDENTITY, self.white),
        };
        let [red, green, blue] = without_negatives([self.red, self.green, self.blue].map(|c| chad.apply(c.to_array())));
        let mut tags: Vec<([u8; 4], Vec<u8>)> = vec![
            (*b"desc", mluc(&self.description)),
            (*b"cprt", mluc(&self.copyright)),
            (*b"wtpt", xyz(white)),
            (*b"rXYZ", xyz(red)),
            (*b"gXYZ", xyz(green)),
            (*b"bXYZ", xyz(blue)),
            (*b"chad", sf32(chad.0.as_flattened())),
            (*b"lumi", xyz(self.white.scaled(self.luminance))),
        ];
        let trc = curve(self.tone);
        for sig in [*b"rTRC", *b"gTRC", *b"bTRC"] {
            tags.push((sig, trc.clone()));
        }
        tags.push((*b"MHC2", mhc2(&self.mhc2)));
        if let Some(note) = &self.note {
            tags.push((*b"MSCA", text(note)));
        }

        // Header (128 bytes) + tag count + table, then the tag bodies, each
        // starting on a 4-byte boundary.
        let table_end = 128 + 4 + 12 * tags.len();
        let mut body = Vec::new();
        let mut table = Vec::new();
        for (sig, data) in &tags {
            let offset = table_end + body.len();
            table.extend_from_slice(sig);
            table.extend_from_slice(&(offset as u32).to_be_bytes());
            table.extend_from_slice(&(data.len() as u32).to_be_bytes());
            body.extend_from_slice(data);
            while body.len() % 4 != 0 {
                body.push(0);
            }
        }
        let size = table_end + body.len();

        let mut out = Vec::with_capacity(size);
        out.extend_from_slice(&(size as u32).to_be_bytes()); // profile size
        out.extend_from_slice(b"\0\0\0\0"); // preferred CMM: none
        out.extend_from_slice(&[4, 0x30, 0, 0]); // version 4.3 (ICC.1:2010, the newest version Windows lists)
        out.extend_from_slice(b"mntr"); // display device
        out.extend_from_slice(b"RGB ");
        out.extend_from_slice(b"XYZ ");
        out.extend_from_slice(&date_now());
        out.extend_from_slice(b"acsp");
        out.extend_from_slice(b"MSFT"); // primary platform
        out.extend_from_slice(&[0; 4]); // flags
        out.extend_from_slice(&[0; 4]); // device manufacturer
        out.extend_from_slice(&[0; 4]); // device model
        out.extend_from_slice(&[0; 8]); // device attributes
        out.extend_from_slice(&[0; 4]); // rendering intent: perceptual
        for v in PCS_WHITE.to_array() {
            out.extend_from_slice(&s15f16(v)); // PCS illuminant: D50
        }
        out.extend_from_slice(b"cprb"); // creator: colorprobe
        out.extend_from_slice(&[0; 16]); // profile ID (optional)
        out.resize(128, 0); // reserved
        out.extend_from_slice(&(tags.len() as u32).to_be_bytes());
        out.extend_from_slice(&table);
        out.extend_from_slice(&body);
        out
    }
}

/// Adapting very saturated primaries to D50 can make a component slightly
/// negative (P3 red's Z, by 0.001), and Windows may reject such a profile.
/// Raise those to zero and take the difference from the largest primary in
/// that component, so that the three still add up to white.
fn without_negatives(mut colorants: [[f64; 3]; 3]) -> [Xyz; 3] {
    for k in 0..3 {
        let missing: f64 = colorants.iter().map(|c| (-c[k]).max(0.0)).sum();
        let largest = (0..3).max_by(|&a, &b| colorants[a][k].total_cmp(&colorants[b][k])).expect("three primaries");
        for c in &mut colorants {
            c[k] = c[k].max(0.0);
        }
        colorants[largest][k] -= missing;
    }
    colorants.map(Xyz::from_array)
}

fn s15f16(v: f64) -> [u8; 4] {
    ((v * 65536.0).round() as i32).to_be_bytes()
}

fn xyz(v: Xyz) -> Vec<u8> {
    let mut d = b"XYZ \0\0\0\0".to_vec();
    for c in v.to_array() {
        d.extend_from_slice(&s15f16(c));
    }
    d
}

fn sf32(values: &[f64]) -> Vec<u8> {
    let mut d = b"sf32\0\0\0\0".to_vec();
    for v in values {
        d.extend_from_slice(&s15f16(*v));
    }
    d
}

/// A multi-localized Unicode string with one English entry.
fn mluc(s: &str) -> Vec<u8> {
    let utf16: Vec<u8> = s.encode_utf16().flat_map(u16::to_be_bytes).collect();
    let mut d = b"mluc\0\0\0\0".to_vec();
    d.extend_from_slice(&1u32.to_be_bytes()); // one record
    d.extend_from_slice(&12u32.to_be_bytes()); // record size
    d.extend_from_slice(b"enUS");
    d.extend_from_slice(&(utf16.len() as u32).to_be_bytes());
    d.extend_from_slice(&28u32.to_be_bytes()); // offset of the string
    d.extend_from_slice(&utf16);
    d
}

fn text(s: &str) -> Vec<u8> {
    let mut d = b"text\0\0\0\0".to_vec();
    d.extend_from_slice(s.as_bytes());
    d.push(0);
    d
}

fn curve(tone: ToneCurve) -> Vec<u8> {
    match tone {
        ToneCurve::Gamma(g) => {
            // `curv` with one entry: a gamma in u8Fixed8.
            let mut d = b"curv\0\0\0\0".to_vec();
            d.extend_from_slice(&1u32.to_be_bytes());
            d.extend_from_slice(&((g * 256.0).round() as u16).to_be_bytes());
            d
        }
        ToneCurve::Srgb => {
            // Parametric function type 3: Y = (aX + b)^g for X ≥ d, else cX.
            let mut d = b"para\0\0\0\0".to_vec();
            d.extend_from_slice(&3u16.to_be_bytes());
            d.extend_from_slice(&[0, 0]);
            for v in [2.4, 1.0 / 1.055, 0.055 / 1.055, 1.0 / 12.92, 0.04045] {
                d.extend_from_slice(&s15f16(v));
            }
            d
        }
    }
}

/// The `MHC2` tag: header, matrix, then three `sf32` lookup tables.
fn mhc2(m: &Mhc2) -> Vec<u8> {
    let n = m.luts[0].len();
    assert!(
        (2..=4096).contains(&n) && m.luts.iter().all(|l| l.len() == n),
        "MHC2 lookup tables need 2 to 4096 entries each, all the same length"
    );
    let matrix_at = 36u32;
    let lut_at = |i: u32| matrix_at + 48 + i * (8 + 4 * n as u32);
    let mut d = b"MHC2\0\0\0\0".to_vec();
    d.extend_from_slice(&(n as u32).to_be_bytes());
    d.extend_from_slice(&s15f16(m.min_nits));
    d.extend_from_slice(&s15f16(m.max_nits));
    d.extend_from_slice(&matrix_at.to_be_bytes());
    for i in 0..3 {
        d.extend_from_slice(&lut_at(i).to_be_bytes());
    }
    for row in &m.matrix {
        for v in row {
            d.extend_from_slice(&s15f16(*v));
        }
    }
    for lut in &m.luts {
        d.extend_from_slice(&sf32(lut));
    }
    d
}

/// The current UTC date and time as an ICC dateTimeNumber.
fn date_now() -> [u8; 12] {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let (days, rest) = (secs / 86400, secs % 86400);
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    let mut out = [0u8; 12];
    for (i, v) in [year, month, day, (rest / 3600) as i64, (rest / 60 % 60) as i64, (rest % 60) as i64]
        .into_iter()
        .enumerate()
    {
        out[2 * i..2 * i + 2].copy_from_slice(&(v as u16).to_be_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::icc::IccProfile;
    use crate::color::rgb_space::RgbSpace;

    fn sample() -> DisplayProfile {
        let m = RgbSpace::display_p3().rgb_to_xyz();
        let col = |c: usize| Xyz::from_array([m.0[0][c], m.0[1][c], m.0[2][c]]);
        DisplayProfile {
            description: "colorprobe test".into(),
            copyright: "none".into(),
            red: col(0),
            green: col(1),
            blue: col(2),
            white: crate::color::temperature::D65.to_xyz(1.0),
            luminance: 160.0,
            tone: ToneCurve::Srgb,
            colorants: Colorants::Absolute,
            mhc2: Mhc2 {
                min_nits: 0.2,
                max_nits: 160.0,
                matrix: [[0.9, 0.0, 0.0, 0.0], [0.0, 0.95, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]],
                lut_size: 5,
                luts: [vec![0.0, 0.2, 0.5, 0.8, 1.0], vec![0.0, 0.25, 0.5, 0.75, 1.0], vec![0.0, 0.3, 0.5, 0.7, 1.0]],
            },
            note: Some("{'Generator':'test'}".into()),
        }
    }

    #[test]
    fn our_reader_reads_back_what_we_write() {
        for colorants in [Colorants::Absolute, Colorants::AdaptedToD50] {
            reads_back(&DisplayProfile { colorants, ..sample() });
        }
    }

    fn reads_back(p: &DisplayProfile) {
        let bytes = p.to_bytes();
        assert_eq!(bytes.len() % 4, 0);
        assert_eq!(u32::from_be_bytes(bytes[0..4].try_into().unwrap()) as usize, bytes.len());
        let back = IccProfile::parse(&bytes).unwrap();
        assert_eq!(back.description.as_deref(), Some("colorprobe test"));
        let p3 = RgbSpace::display_p3();
        // Adapted, P3 red loses its slightly negative Z.
        let close = if p.colorants == Colorants::Absolute { 1e-4 } else { 0.002 };
        for (got, want) in back.primaries().unwrap().iter().zip([p3.red, p3.green, p3.blue]) {
            assert!((got.x - want.x).abs() < close && (got.y - want.y).abs() < close, "{got:?} vs {want:?}");
        }
        assert!((back.luminance.unwrap() - 160.0).abs() < 1e-3);
        let mhc2 = back.mhc2.unwrap();
        assert_eq!(mhc2.lut_size, 5);
        assert!((mhc2.min_nits - 0.2).abs() < 1e-4);
        assert!((mhc2.matrix[1][1] - 0.95).abs() < 1e-4);
        for (got, want) in mhc2.luts.iter().zip(&p.mhc2.luts) {
            for (a, b) in got.iter().zip(want) {
                assert!((a - b).abs() < 1e-4);
            }
        }
    }

    #[test]
    fn mhc2_tag_layout_matches_microsofts() {
        // Windows' HDR Calibration app writes 2-entry tables at offsets 84,
        // 100 and 116, with the matrix at 36.
        let mut m = sample().mhc2;
        m.luts = [vec![0.0, 1.0], vec![0.0, 1.0], vec![0.0, 1.0]];
        let d = mhc2(&m);
        let at = |i: usize| u32::from_be_bytes(d[i..i + 4].try_into().unwrap());
        assert_eq!((at(20), at(24), at(28), at(32)), (36, 84, 100, 116));
        assert_eq!(d.len(), 132);
        assert_eq!(&d[84..88], b"sf32");
    }
}
