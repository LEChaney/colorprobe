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
    /// The Windows hardware color tag, if present.
    pub mhc2: Option<Mhc2>,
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

        Ok(IccProfile {
            description: tag("desc").and_then(text_tag),
            red: r.and_then(Xyz::xy),
            green: g.and_then(Xyz::xy),
            blue: b.and_then(Xyz::xy),
            white,
            luminance: tag("lumi").and_then(xyz_tag).map(|v| v.y),
            has_vcgt: tag("vcgt").is_some(),
            mhc2: tag("MHC2").and_then(mhc2_tag),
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
    let m = Mat3([
        [0.8951, 0.2664, -0.1614],
        [-0.7502, 1.7135, 0.0367],
        [0.0389, -0.0685, 1.0296],
    ]);
    let (a, b) = (m.apply(from.to_array()), m.apply(to.to_array()));
    let scale = Mat3::diagonal([b[0] / a[0], b[1] / a[1], b[2] / a[2]]);
    m.inverse().expect("Bradford matrix is invertible") * scale * m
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
        assert!(p.mhc2.is_none());
    }

    #[test]
    fn rejects_non_icc() {
        assert!(IccProfile::parse(&[0u8; 200]).is_err());
    }
}
