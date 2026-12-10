//! Converting colors the way a color-managed app does.
//!
//! When Windows doesn't manage colors (Auto Color Management off), an app
//! that wants a color shown correctly has to work out the RGB values for it
//! from the display's profile. For the usual "matrix/shaper" profile that
//! takes three steps:
//!
//! 1. Adapt the color to D50, the white every ICC profile is written for.
//! 2. Multiply by the inverse of the profile's red, green and blue colorants.
//!    This gives the linear share of each channel. Shares outside 0–1 are
//!    colors the display can't show; they are cut off.
//! 3. Run each share backwards through the profile's tone curve (`rTRC`,
//!    `gTRC`, `bTRC`) to get the value to send.

use super::adaptation::Method;
use super::icc_write::PCS_WHITE;
use super::matrix::Mat3;
use super::patch_color::PatchColor;
use super::temperature::D65;
use super::xyz::Xyz;

/// The part of an ICC display profile that color-managed apps convert with.
#[derive(Debug, Clone, PartialEq)]
pub struct MatrixShaper {
    /// XYZ (relative to D50, white Y = 1) → linear device RGB.
    from_pcs: Mat3,
    curves: [Curve; 3],
}

/// An ICC tone curve: encoded value → linear light, both 0–1.
#[derive(Debug, Clone, PartialEq)]
enum Curve {
    /// Evenly spaced entries (at least two).
    Table(Vec<f64>),
    /// (a·x + b)^g + e from x = d up, c·x + f below.
    Formula { g: f64, a: f64, b: f64, c: f64, d: f64, e: f64, f: f64 },
}

impl MatrixShaper {
    /// From the colorants exactly as the profile stores them, and the bodies
    /// of its three TRC tags. `None` if they make no sense.
    pub fn new(colorants: [Xyz; 3], trc: [&[u8]; 3]) -> Option<MatrixShaper> {
        let [r, g, b] = colorants.map(Xyz::to_array);
        Some(MatrixShaper {
            from_pcs: Mat3::from_columns(r, g, b).inverse()?,
            curves: [Curve::parse(trc[0])?, Curve::parse(trc[1])?, Curve::parse(trc[2])?],
        })
    }

    /// The 8-bit values an app sends to show `color`.
    pub fn convert(&self, color: PatchColor) -> [u8; 3] {
        let to_d50 = Method::Bradford.matrix(D65.to_xyz(1.0), PCS_WHITE);
        let linear = self.from_pcs.apply(to_d50.apply(color.target_xyz().to_array()));
        std::array::from_fn(|c| (self.curves[c].encode(linear[c]) * 255.0).round() as u8)
    }

    /// Does the profile follow the ICC rule that full red, green and blue add
    /// up to D50? If not, apps that trust it tint every color.
    pub fn white_is_neutral(&self) -> bool {
        const TOLERANCE: f64 = 0.02;
        self.from_pcs.apply(PCS_WHITE.to_array()).iter().all(|share| (share - 1.0).abs() < TOLERANCE)
    }
}

impl Curve {
    /// A `curv` or `para` tag.
    fn parse(d: &[u8]) -> Option<Curve> {
        let u16_at = |at: usize| Some(u16::from_be_bytes(d.get(at..at + 2)?.try_into().ok()?));
        let power = |g: f64| Curve::Formula { g, a: 1.0, b: 0.0, c: 0.0, d: 0.0, e: 0.0, f: 0.0 };
        match d.get(..4)? {
            b"curv" => match u32::from_be_bytes(d.get(8..12)?.try_into().ok()?) as usize {
                0 => Some(power(1.0)),
                1 => Some(power(f64::from(u16_at(12)?) / 256.0)),
                n => (0..n).map(|i| Some(f64::from(u16_at(12 + 2 * i)?) / 65535.0)).collect::<Option<_>>().map(Curve::Table),
            },
            b"para" => {
                let p = |i: usize| {
                    let at = 12 + 4 * i;
                    Some(f64::from(i32::from_be_bytes(d.get(at..at + 4)?.try_into().ok()?)) / 65536.0)
                };
                let kind = u16_at(8)?;
                let g = p(0)?;
                if kind == 0 {
                    return Some(power(g));
                }
                let (a, b) = (p(1)?, p(2)?);
                let knee = -b / a;
                let curve = match kind {
                    1 => Curve::Formula { g, a, b, c: 0.0, d: knee, e: 0.0, f: 0.0 },
                    2 => Curve::Formula { g, a, b, c: 0.0, d: knee, e: p(3)?, f: p(3)? },
                    3 => Curve::Formula { g, a, b, c: p(3)?, d: p(4)?, e: 0.0, f: 0.0 },
                    4 => Curve::Formula { g, a, b, c: p(3)?, d: p(4)?, e: p(5)?, f: p(6)? },
                    _ => return None,
                };
                Some(curve)
            }
            _ => None,
        }
    }

    fn decode(&self, x: f64) -> f64 {
        match self {
            Curve::Table(t) => {
                let at = x * (t.len() - 1) as f64;
                let i = (at as usize).min(t.len() - 2);
                t[i] + (t[i + 1] - t[i]) * (at - i as f64)
            }
            Curve::Formula { g, a, b, c, d, e, f } => {
                if x >= *d {
                    (a * x + b).max(0.0).powf(*g) + e
                } else {
                    c * x + f
                }
            }
        }
    }

    /// The value that gives this much light. Tone curves only go up, so
    /// halving the range finds it.
    fn encode(&self, light: f64) -> f64 {
        if light <= self.decode(0.0) {
            return 0.0;
        }
        if light >= self.decode(1.0) {
            return 1.0;
        }
        let (mut low, mut high) = (0.0, 1.0);
        for _ in 0..30 {
            let middle = (low + high) / 2.0;
            if self.decode(middle) < light { low = middle } else { high = middle }
        }
        (low + high) / 2.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::patch_color::StandardSpace;
    use crate::color::rgb_space::{RgbSpace, TransferFunction};

    /// Colorants adapted to D50, as profiles store them.
    fn colorants(space: &RgbSpace) -> [Xyz; 3] {
        let m = Method::Bradford.matrix(space.white.to_xyz(1.0), PCS_WHITE) * space.rgb_to_xyz();
        std::array::from_fn(|c| Xyz::new(m.0[0][c], m.0[1][c], m.0[2][c]))
    }

    fn gamma_tag(g: f64) -> Vec<u8> {
        let mut d = b"curv\0\0\0\0\0\0\0\x01".to_vec();
        d.extend(((g * 256.0).round() as u16).to_be_bytes());
        d
    }

    fn table_tag(f: impl Fn(f64) -> f64) -> Vec<u8> {
        const N: u32 = 1024;
        let mut d = b"curv\0\0\0\0".to_vec();
        d.extend(N.to_be_bytes());
        for i in 0..N {
            d.extend(((f(f64::from(i) / f64::from(N - 1)) * 65535.0).round() as u16).to_be_bytes());
        }
        d
    }

    fn para_tag(kind: u16, values: &[f64]) -> Vec<u8> {
        let mut d = b"para\0\0\0\0".to_vec();
        d.extend(kind.to_be_bytes());
        d.extend([0, 0]);
        for v in values {
            d.extend(((v * 65536.0).round() as i32).to_be_bytes());
        }
        d
    }

    #[test]
    fn a_display_matching_the_color_space_gets_the_values_unchanged() {
        let srgb = RgbSpace::srgb();
        let table = table_tag(|v| srgb.transfer.decode(v));
        let formula = para_tag(3, &[2.4, 1.0 / 1.055, 0.055 / 1.055, 1.0 / 12.92, 0.04045]);
        for trc in [&table, &formula] {
            let s = MatrixShaper::new(colorants(&srgb), [trc; 3]).unwrap();
            assert!(s.white_is_neutral());
            for rgb in [[255, 255, 255], [0, 0, 0], [5, 5, 5], [255, 0, 0], [12, 200, 77]] {
                assert_eq!(s.convert(PatchColor::Untagged8(rgb)), rgb);
            }
        }
    }

    #[test]
    fn wide_colors_reach_the_panel_and_stop_at_its_limits() {
        let adobe = RgbSpace::adobe_rgb();
        let trc = gamma_tag(2.2);
        let s = MatrixShaper::new(colorants(&adobe), [&trc; 3]).unwrap();
        let full_green = |space| PatchColor::Encoded { space, rgb: [0.0, 1.0, 0.0] };
        assert_eq!(s.convert(full_green(StandardSpace::AdobeRgb)), [0, 255, 0]);
        // sRGB green needs some red on an Adobe RGB panel: a known value.
        let [r, g, b] = s.convert(PatchColor::Untagged8([0, 255, 0]));
        assert!(r.abs_diff(144) <= 1 && g == 255 && b.abs_diff(60) <= 1, "{r} {g} {b}");
        // Rec.2020 green is beyond the panel.
        assert_eq!(s.convert(full_green(StandardSpace::Rec2020))[1], 255);
    }

    #[test]
    fn gray_follows_the_profiles_tone_curve() {
        let trc = gamma_tag(2.2);
        let s = MatrixShaper::new(colorants(&RgbSpace::display_p3()), [&trc; 3]).unwrap();
        let light = TransferFunction::Srgb.decode(40.0 / 255.0);
        let want = (light.powf(1.0 / 2.2) * 255.0).round() as u8;
        assert_eq!(s.convert(PatchColor::Untagged8([40; 3])), [want; 3]);
    }

    #[test]
    fn unadapted_colorants_are_noticed() {
        let m = RgbSpace::srgb().rgb_to_xyz();
        let raw = std::array::from_fn(|c| Xyz::new(m.0[0][c], m.0[1][c], m.0[2][c]));
        let trc = gamma_tag(2.2);
        let s = MatrixShaper::new(raw, [&trc; 3]).unwrap();
        assert!(!s.white_is_neutral());
        assert_ne!(s.convert(PatchColor::Untagged8([255; 3])), [255; 3]);
    }

    #[test]
    fn rejects_broken_tags() {
        let c = colorants(&RgbSpace::srgb());
        assert!(MatrixShaper::new(c, [b"curv\0\0\0\0\0\0\x04\0"; 3]).is_none());
        assert!(MatrixShaper::new([c[0]; 3], [&gamma_tag(2.2); 3]).is_none());
    }
}
