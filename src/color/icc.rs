//! Reading the parts of an ICC display profile that matter to Windows.
//!
//! A display profile (.icc / .icm) describes how a display reproduces color.
//! A classic "matrix" profile stores the XYZ of the display's red, green and
//! blue (`rXYZ`, `gXYZ`, `bXYZ`), its white (`wtpt`), tone curves, and often a
//! `vcgt` calibration curve that is loaded into the graphics card.
//!
//! A twist: ICC stores the primaries *chromatically adapted* to D50, the
//! standard's reference white. The `chad` tag records the adaptation used,
//! so undoing it gives the display's real primaries.
//!
//! Windows' newer color pipeline adds an `MHC2` tag ("Microsoft Hardware
//! Color v2"): a 3×4 matrix and per-channel lookup tables that the display
//! hardware applies after composition, plus the display's luminance range.

use super::matrix::Mat3;
use super::matrix_shaper::MatrixShaper;
use super::temperature::D50;
use super::xyz::{Xy, Xyz};

/// What a display profile says about its display.
#[derive(Debug, Clone, PartialEq)]
pub struct IccProfile {
    pub description: Option<String>,
    /// Real (un-adapted) chromaticities of the primaries, if the profile has them.
    pub red: Option<Xy>,
    pub green: Option<Xy>,
    pub blue: Option<Xy>,
    /// Real white: the sum of the three primaries, or the `wtpt` tag.
    pub white: Option<Xy>,
    /// Peak luminance from the `lumi` tag, in cd/m².
    pub luminance: Option<f64>,
    /// Has a graphics-card calibration curve (`vcgt`).
    pub has_vcgt: bool,
    /// That curve's red, green and blue tables (0..1 in, 0..1 out), when it
    /// is in a form this reader understands.
    pub vcgt: Option<[Vec<f64>; 3]>,
    /// The Windows hardware color tag, if present.
    pub mhc2: Option<Mhc2>,
    /// Pure red, green and blue looked up in the profile's main table
    /// (`A2B0`), exactly as stored: relative to a D50 white, not undone.
    /// LUT profiles (DisplayCAL's XYZLUT) describe the display with this
    /// table; Windows reads these numbers as the display's primaries.
    pub table_corners: Option<[Xy; 3]>,
    /// What color-managed apps convert with: the colorants and tone curves.
    pub shaper: Option<MatrixShaper>,
    /// All tag signatures, for the curious.
    pub tags: Vec<String>,
}

/// The contents of an `MHC2` tag.
#[derive(Debug, Clone, PartialEq)]
pub struct Mhc2 {
    pub min_nits: f64,
    pub max_nits: f64,
    /// 3×4 matrix (row-major), applied in linear XYZ.
    pub matrix: [[f64; 4]; 3],
    /// Entries per channel in the output lookup tables.
    pub lut_size: u32,
    /// The red, green and blue output curves (0..1 in, 0..1 out).
    pub luts: [Vec<f64>; 3],
}

impl Mhc2 {
    /// True when the matrix leaves colors unchanged.
    pub fn matrix_is_identity(&self) -> bool {
        self.matrix.iter().enumerate().all(|(r, row)| {
            row.iter()
                .enumerate()
                .all(|(c, v)| (v - if r == c { 1.0 } else { 0.0 }).abs() < 1e-4)
        })
    }
}

#[derive(Debug, thiserror::Error)]
pub enum IccError {
    #[error("not an ICC profile ({0})")]
    NotIcc(&'static str),
    #[error("reading the profile: {0}")]
    Io(#[from] std::io::Error),
}

impl IccProfile {
    pub fn load(path: &std::path::Path) -> Result<IccProfile, IccError> {
        IccProfile::parse(&std::fs::read(path)?)
    }

    /// Whether the profile has primaries (a matrix/shaper profile, or a LUT
    /// profile with matrix tags as a fallback).
    pub fn primaries(&self) -> Option<[Xy; 3]> {
        Some([self.red?, self.green?, self.blue?])
    }

    pub fn parse(data: &[u8]) -> Result<IccProfile, IccError> {
        if data.len() < 132 {
            return Err(IccError::NotIcc("too short"));
        }
        if &data[36..40] != b"acsp" {
            return Err(IccError::NotIcc("no 'acsp' signature"));
        }
        let count = be_u32(data, 128).ok_or(IccError::NotIcc("no tag table"))? as usize;
        let mut tags: Vec<(String, &[u8])> = Vec::new();
        for i in 0..count.min(200) {
            let at = 132 + 12 * i;
            let (Some(sig), Some(off), Some(len)) = (data.get(at..at + 4), be_u32(data, at + 4), be_u32(data, at + 8))
            else {
                break;
            };
            if let Some(body) = data.get(off as usize..off as usize + len as usize) {
                tags.push((String::from_utf8_lossy(sig).into_owned(), body));
            }
        }
        let tag = |name: &str| tags.iter().find(|(s, _)| s == name).map(|(_, b)| *b);
        let pcs_is_lab = &data[20..24] == b"Lab ";

        // Undo the chromatic adaptation to D50.
        let wtpt = tag("wtpt").and_then(xyz_tag);
        let chad = tag("chad").and_then(sf32_matrix).or_else(|| {
            // Version 2 profiles without `chad`: assume Bradford from the
            // media white (the display's real white) to D50.
            wtpt.map(|w| bradford(w, D50.to_xyz(1.0)))
        });
        let undo = chad.and_then(|m| m.inverse()).unwrap_or(Mat3::IDENTITY);
        let real = |name: &str| tag(name).and_then(xyz_tag).map(|v| Xyz::from_array(undo.apply(v.to_array())));
        let (r, g, b) = (real("rXYZ"), real("gXYZ"), real("bXYZ"));
        let white = match (r, g, b) {
            (Some(r), Some(g), Some(b)) => Xyz::from_array([r.x + g.x + b.x, r.y + g.y + b.y, r.z + g.z + b.z]).xy(),
            _ => wtpt.map(|w| Xyz::from_array(undo.apply(w.to_array()))).and_then(Xyz::xy),
        };

        let colorant = |name: &str| tag(name).and_then(xyz_tag);
        let shaper = (|| {
            MatrixShaper::new(
                [colorant("rXYZ")?, colorant("gXYZ")?, colorant("bXYZ")?],
                [tag("rTRC")?, tag("gTRC")?, tag("bTRC")?],
            )
        })();

        Ok(IccProfile {
            description: tag("desc").and_then(text_tag),
            red: r.and_then(Xyz::xy),
            green: g.and_then(Xyz::xy),
            blue: b.and_then(Xyz::xy),
            white,
            luminance: tag("lumi").and_then(xyz_tag).map(|v| v.y),
            has_vcgt: tag("vcgt").is_some(),
            vcgt: tag("vcgt").and_then(vcgt_tag),
            mhc2: tag("MHC2").and_then(mhc2_tag),
            table_corners: tag("A2B0").and_then(|t| lut_corners(t, pcs_is_lab)),
            shaper,
            tags: tags.into_iter().map(|(s, _)| s).collect(),
        })
    }
}

fn be_u32(d: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(d.get(at..at + 4)?.try_into().ok()?))
}

fn s15f16(d: &[u8], at: usize) -> Option<f64> {
    Some(f64::from(be_u32(d, at)? as i32) / 65536.0)
}

/// A `vcgt` tag: per-channel tables (type 0), or gamma, min and max per
/// channel (type 1), which are turned into 256-entry tables.
fn vcgt_tag(d: &[u8]) -> Option<[Vec<f64>; 3]> {
    const FORMULA_SIZE: usize = 256;
    let be_u16 = |at: usize| Some(u16::from_be_bytes(d.get(at..at + 2)?.try_into().ok()?));
    let channel = |c: usize| -> Option<Vec<f64>> {
        match be_u32(d, 8)? {
            0 => {
                let (channels, count, size) = (be_u16(12)? as usize, be_u16(14)? as usize, be_u16(16)? as usize);
                if count < 2 || !matches!(channels, 1 | 3) {
                    return None;
                }
                let start = 18 + c.min(channels - 1) * count * size;
                (0..count)
                    .map(|i| match size {
                        1 => Some(f64::from(*d.get(start + i)?) / 255.0),
                        2 => Some(f64::from(be_u16(start + 2 * i)?) / 65535.0),
                        _ => None,
                    })
                    .collect()
            }
            1 => {
                let at = 12 + 12 * c;
                let (gamma, min, max) = (s15f16(d, at)?, s15f16(d, at + 4)?, s15f16(d, at + 8)?);
                Some((0..FORMULA_SIZE).map(|i| min + (max - min) * (i as f64 / (FORMULA_SIZE - 1) as f64).powf(gamma)).collect())
            }
            _ => None,
        }
    };
    Some([channel(0)?, channel(1)?, channel(2)?])
}

/// Look up pure red, green and blue in an `mft2` (16-bit) or `mft1` (8-bit)
/// table: input curves, a grid, output curves. Returns the PCS chromaticities.
/// `mAB` tables (rare in display profiles) are not read.
fn lut_corners(d: &[u8], pcs_is_lab: bool) -> Option<[Xy; 3]> {
    let wide = match d.get(..4)? {
        b"mft2" => true,
        b"mft1" => false,
        _ => return None,
    };
    let (inputs, outputs, grid) = (*d.get(8)? as usize, *d.get(9)? as usize, *d.get(10)? as usize);
    if inputs != 3 || outputs != 3 || grid < 2 {
        return None;
    }
    let (in_len, out_len, mut at) = if wide {
        let n = |o| Some(usize::from(u16::from_be_bytes(d.get(o..o + 2)?.try_into().ok()?)));
        (n(48)?, n(50)?, 52)
    } else {
        (256, 256, 48)
    };
    let max = if wide { 65535.0 } else { 255.0 };
    let value = |o: usize| -> Option<f64> {
        Some(if wide { f64::from(u16::from_be_bytes(d.get(o..o + 2)?.try_into().ok()?)) } else { f64::from(*d.get(o)?) } / max)
    };
    let step = if wide { 2 } else { 1 };
    let curve = |start: usize, len: usize, x: f64| -> Option<f64> {
        let f = x * (len - 1) as f64;
        let i = (f as usize).min(len - 2);
        let (a, b) = (value(start + step * i)?, value(start + step * (i + 1))?);
        Some(a + (b - a) * (f - i as f64))
    };
    let input_start = at;
    at += step * in_len * inputs;
    let grid_start = at;
    at += step * outputs * grid.pow(3);
    let output_start = at;

    let corner = |rgb: [f64; 3]| -> Option<Xy> {
        let mut index = 0;
        for (c, v) in rgb.iter().enumerate() {
            let x = curve(input_start + step * in_len * c, in_len, *v)?;
            index = index * grid + (x * (grid - 1) as f64).round() as usize;
        }
        let pcs: Vec<f64> = (0..3)
            .map(|c| curve(output_start + step * out_len * c, out_len, value(grid_start + step * (outputs * index + c))?))
            .collect::<Option<_>>()?;
        let xyz = if pcs_is_lab {
            // Legacy 16-bit Lab encoding (also used by 8-bit tables).
            let scale = if wide { 65535.0 / 65280.0 } else { 1.0 };
            let (l, a, b) = (pcs[0] * scale * 100.0, pcs[1] * scale * 255.0 - 128.0, pcs[2] * scale * 255.0 - 128.0);
            lab_to_xyz_d50(l, a, b)
        } else {
            // u1Fixed15: 1.0 is stored as 0x8000.
            Xyz::from_array(pcs.iter().map(|v| v * 65535.0 / 32768.0).collect::<Vec<_>>().try_into().ok()?)
        };
        xyz.xy()
    };
    Some([corner([1.0, 0.0, 0.0])?, corner([0.0, 1.0, 0.0])?, corner([0.0, 0.0, 1.0])?])
}

fn lab_to_xyz_d50(l: f64, a: f64, b: f64) -> Xyz {
    let fy = (l + 16.0) / 116.0;
    let (fx, fz) = (fy + a / 500.0, fy - b / 200.0);
    let inv = |f: f64| if f > 6.0 / 29.0 { f * f * f } else { 3.0 * (6.0f64 / 29.0).powi(2) * (f - 4.0 / 29.0) };
    let w = D50.to_xyz(1.0);
    Xyz::from_array([w.x * inv(fx), w.y * inv(fy), w.z * inv(fz)])
}

/// An `XYZ ` type tag: type signature, 4 reserved bytes, then X, Y, Z.
fn xyz_tag(d: &[u8]) -> Option<Xyz> {
    (d.get(..4)? == b"XYZ ").then_some(())?;
    Some(Xyz::from_array([s15f16(d, 8)?, s15f16(d, 12)?, s15f16(d, 16)?]))
}

/// An `sf32` tag holding nine numbers: a 3×3 matrix, row by row.
fn sf32_matrix(d: &[u8]) -> Option<Mat3> {
    (d.get(..4)? == b"sf32").then_some(())?;
    let v: Vec<f64> = (0..9).map(|i| s15f16(d, 8 + 4 * i)).collect::<Option<_>>()?;
    Some(Mat3([[v[0], v[1], v[2]], [v[3], v[4], v[5]], [v[6], v[7], v[8]]]))
}

/// A `desc` (ICC v2 ASCII) or `mluc` (v4 UTF-16) text tag.
fn text_tag(d: &[u8]) -> Option<String> {
    let text = match d.get(..4)? {
        b"desc" => {
            let n = be_u32(d, 8)? as usize;
            String::from_utf8_lossy(d.get(12..12 + n)?).into_owned()
        }
        b"mluc" => {
            // First record: language, country, length, offset (from tag start).
            let len = be_u32(d, 20)? as usize;
            let off = be_u32(d, 24)? as usize;
            let units: Vec<u16> = d
                .get(off..off + len)?
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| u16::from_be_bytes(*c))
                .collect();
            String::from_utf16_lossy(&units)
        }
        _ => return None,
    };
    let text = text.trim_end_matches('\0').trim().to_owned();
    (!text.is_empty()).then_some(text)
}

/// The `MHC2` tag (layout from Microsoft's MHC documentation and
/// community notes): signature, reserved, LUT size, min/max luminance,
/// then offsets to the matrix and the three LUTs, relative to the tag start.
fn mhc2_tag(d: &[u8]) -> Option<Mhc2> {
    (d.get(..4)? == b"MHC2").then_some(())?;
    let lut_size = be_u32(d, 8)?;
    let min_nits = s15f16(d, 12)?;
    let max_nits = s15f16(d, 16)?;
    let m_off = be_u32(d, 20)? as usize;
    let mut matrix = [[0.0; 4]; 3];
    for (r, row) in matrix.iter_mut().enumerate() {
        for (c, v) in row.iter_mut().enumerate() {
            *v = s15f16(d, m_off + 4 * (4 * r + c))?;
        }
    }
    // Each curve is an `sf32` element: type, reserved, then the values.
    let lut = |at: usize| -> Option<Vec<f64>> {
        let off = be_u32(d, at)? as usize;
        (d.get(off..off + 4)? == b"sf32").then_some(())?;
        (0..lut_size as usize).map(|i| s15f16(d, off + 8 + 4 * i)).collect()
    };
    let luts = [lut(24).unwrap_or_default(), lut(28).unwrap_or_default(), lut(32).unwrap_or_default()];
    Some(Mhc2 {
        min_nits,
        max_nits,
        matrix,
        lut_size,
        luts,
    })
}

/// The Bradford chromatic adaptation matrix from white `from` to white `to`.
fn bradford(from: Xyz, to: Xyz) -> Mat3 {
    super::adaptation::Method::Bradford.matrix(from, to)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::rgb_space::RgbSpace;
    use crate::color::temperature::D65;

    fn put_s15f16(v: f64) -> [u8; 4] {
        ((v * 65536.0).round() as i32).to_be_bytes()
    }

    fn xyz_body(v: [f64; 3]) -> Vec<u8> {
        let mut b = b"XYZ \0\0\0\0".to_vec();
        for c in v {
            b.extend(put_s15f16(c));
        }
        b
    }

    /// A tiny profile with D50-adapted sRGB primaries and a `chad` tag.
    fn srgb_profile() -> Vec<u8> {
        let srgb = RgbSpace::srgb().rgb_to_xyz();
        let chad = bradford(D65.to_xyz(1.0), D50.to_xyz(1.0));
        let col = |i: usize| chad.apply([srgb.0[0][i], srgb.0[1][i], srgb.0[2][i]]);
        let mut chad_body = b"sf32\0\0\0\0".to_vec();
        for row in chad.0 {
            for v in row {
                chad_body.extend(put_s15f16(v));
            }
        }
        let mut desc = b"desc\0\0\0\0".to_vec();
        desc.extend(5u32.to_be_bytes());
        desc.extend(b"test\0");
        let tags: Vec<(&[u8; 4], Vec<u8>)> = vec![
            (b"rXYZ", xyz_body(col(0))),
            (b"gXYZ", xyz_body(col(1))),
            (b"bXYZ", xyz_body(col(2))),
            (b"chad", chad_body),
            (b"desc", desc),
            (b"vcgt", b"vcgt\0\0\0\0".to_vec()),
        ];
        let mut out = vec![0u8; 128];
        out[36..40].copy_from_slice(b"acsp");
        out.extend((tags.len() as u32).to_be_bytes());
        let mut offset = 132 + 12 * tags.len();
        let mut bodies: Vec<u8> = Vec::new();
        for (sig, body) in &tags {
            out.extend(*sig);
            out.extend((offset as u32).to_be_bytes());
            out.extend((body.len() as u32).to_be_bytes());
            offset += body.len();
            bodies.extend(body);
        }
        out.extend(bodies);
        out
    }

    #[test]
    fn undoes_chromatic_adaptation() {
        let p = IccProfile::parse(&srgb_profile()).unwrap();
        let [r, g, b] = p.primaries().unwrap();
        let close = |a: Xy, x: f64, y: f64| (a.x - x).abs() < 2e-4 && (a.y - y).abs() < 2e-4;
        assert!(close(r, 0.64, 0.33), "{r:?}");
        assert!(close(g, 0.30, 0.60), "{g:?}");
        assert!(close(b, 0.15, 0.06), "{b:?}");
        assert!(close(p.white.unwrap(), 0.3127, 0.3290));
        assert_eq!(p.description.as_deref(), Some("test"));
        assert!(p.has_vcgt);
        assert!(p.vcgt.is_none(), "an empty vcgt has no curves");
        assert!(p.mhc2.is_none());
    }

    #[test]
    fn rejects_non_icc() {
        assert!(IccProfile::parse(&[0u8; 200]).is_err());
    }

    #[test]
    fn reads_table_corners() {
        // A 16-bit table with a 2×2×2 grid and straight 2-entry curves,
        // whose corners hold sRGB's primaries in XYZ.
        let srgb = RgbSpace::srgb();
        let mut t = b"mft2    ".to_vec();
        t.extend([3, 3, 2, 0]);
        for v in [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0] {
            t.extend(put_s15f16(v));
        }
        t.extend(2u16.to_be_bytes());
        t.extend(2u16.to_be_bytes());
        let straight = |t: &mut Vec<u8>| {
            for _ in 0..3 {
                t.extend(0u16.to_be_bytes());
                t.extend(65535u16.to_be_bytes());
            }
        };
        straight(&mut t);
        for i in 0..8 {
            let rgb = [f64::from((i >> 2) & 1), f64::from((i >> 1) & 1), f64::from(i & 1)];
            let xyz = srgb.rgb_to_xyz().apply(rgb);
            for v in xyz {
                t.extend(((v * 32768.0).round() as u16).to_be_bytes());
            }
        }
        straight(&mut t);
        let [r, g, b] = lut_corners(&t, false).unwrap();
        for (got, want) in [(r, srgb.red), (g, srgb.green), (b, srgb.blue)] {
            assert!((got.x - want.x).abs() < 1e-3 && (got.y - want.y).abs() < 1e-3, "{got:?} vs {want:?}");
        }
    }

    #[test]
    fn reads_vcgt_tables_and_formulas() {
        // Type 0: three 16-bit channels of three entries.
        let mut table = b"vcgt\0\0\0\0\0\0\0\0".to_vec();
        for v in [3u16, 3, 2, 0, 0x8000, 0xFFFF, 0, 0x4000, 0xFFFF, 0, 0xC000, 0xFFFF] {
            table.extend(v.to_be_bytes());
        }
        let curves = vcgt_tag(&table).unwrap();
        assert!((curves[0][1] - 0.5).abs() < 1e-4 && (curves[1][1] - 0.25).abs() < 1e-4 && (curves[2][1] - 0.75).abs() < 1e-4);

        // Type 1: gamma 2, from 0 to 1, on every channel.
        let mut formula = b"vcgt\0\0\0\0\0\0\0\x01".to_vec();
        for v in [2u32 << 16, 0, 1 << 16].repeat(3) {
            formula.extend(v.to_be_bytes());
        }
        let curves = vcgt_tag(&formula).unwrap();
        assert!((curves[2][51] - 0.04).abs() < 1e-9 && (curves[0][255] - 1.0).abs() < 1e-9);

        assert!(vcgt_tag(&table[..20]).is_none(), "truncated");
    }
}
