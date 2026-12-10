//! RGB color spaces: sRGB, Display P3, Rec.2020, Adobe RGB.
//!
//! An RGB color space is just three things:
//!
//! 1. **Primaries** — the exact colors (xy chromaticities) of "full red",
//!    "full green" and "full blue". These are the corners of the gamut
//!    triangle.
//! 2. **White point** — the color you get with R = G = B. It fixes how much
//!    of each primary is mixed.
//! 3. **Transfer function** (EOTF) — how the stored number (e.g. 0..255)
//!    maps to light output. Not linear: equal steps in code value give
//!    roughly equal steps in *perceived* brightness.
//!
//! Note that sRGB "red" is not a wavelength. It is a mixture spectrum (from
//! whatever the reference display used) whose xy is (0.64, 0.33). A display
//! with a more saturated red primary can show sRGB red only by deliberately
//! mixing in a bit of its green and blue — which is what color management
//! does.

use super::matrix::Mat3;
use super::temperature::D65;
use super::xyz::{Xy, Xyz};

/// How code values map to linear light.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TransferFunction {
    /// The sRGB piecewise curve (linear toe, then a 2.4 power).
    Srgb,
    /// A pure power law, e.g. 2.2 or 2.4 (BT.1886 on an ideal display).
    Gamma(f64),
    /// SMPTE ST 2084 "PQ": absolute, 0..10000 cd/m², used by HDR10.
    Pq,
}

impl TransferFunction {
    /// Code value in 0..=1 → relative linear light (0..=1, or cd/m² / 10000 for PQ).
    pub fn decode(self, v: f64) -> f64 {
        let v = v.clamp(0.0, 1.0);
        match self {
            TransferFunction::Srgb => {
                if v <= 0.04045 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            }
            TransferFunction::Gamma(g) => v.powf(g),
            TransferFunction::Pq => {
                let (m1, m2) = (0.1593017578125, 78.84375);
                let (c1, c2, c3) = (0.8359375, 18.8515625, 18.6875);
                let p = v.powf(1.0 / m2);
                ((p - c1).max(0.0) / (c2 - c3 * p)).powf(1.0 / m1)
            }
        }
    }

    /// Relative linear light → code value in 0..=1 (inverse of `decode`).
    pub fn encode(self, l: f64) -> f64 {
        let l = l.max(0.0);
        match self {
            TransferFunction::Srgb => {
                if l <= 0.0031308 {
                    12.92 * l
                } else {
                    1.055 * l.powf(1.0 / 2.4) - 0.055
                }
            }
            TransferFunction::Gamma(g) => l.powf(1.0 / g),
            TransferFunction::Pq => {
                let (m1, m2) = (0.1593017578125, 78.84375);
                let (c1, c2, c3) = (0.8359375, 18.8515625, 18.6875);
                let p = l.min(1.0).powf(m1);
                ((c1 + c2 * p) / (1.0 + c3 * p)).powf(m2)
            }
        }
        .clamp(0.0, 1.0)
    }
}

/// A named RGB color space.
#[derive(Debug, Clone, PartialEq)]
pub struct RgbSpace {
    pub name: &'static str,
    pub red: Xy,
    pub green: Xy,
    pub blue: Xy,
    pub white: Xy,
    pub transfer: TransferFunction,
}

impl RgbSpace {
    /// sRGB / Rec.709: the default for the web, Windows desktop and most SDR content.
    pub fn srgb() -> RgbSpace {
        RgbSpace {
            name: "sRGB",
            red: Xy::new(0.64, 0.33),
            green: Xy::new(0.30, 0.60),
            blue: Xy::new(0.15, 0.06),
            white: D65,
            transfer: TransferFunction::Srgb,
        }
    }

    /// Display P3: Apple's wide gamut space (DCI-P3 primaries, D65 white, sRGB curve).
    pub fn display_p3() -> RgbSpace {
        RgbSpace {
            name: "Display P3",
            red: Xy::new(0.680, 0.320),
            green: Xy::new(0.265, 0.690),
            blue: Xy::new(0.150, 0.060),
            white: D65,
            transfer: TransferFunction::Srgb,
        }
    }

    /// Adobe RGB (1998): a wide-gamut space from photography/print.
    pub fn adobe_rgb() -> RgbSpace {
        RgbSpace {
            name: "Adobe RGB",
            red: Xy::new(0.64, 0.33),
            green: Xy::new(0.21, 0.71),
            blue: Xy::new(0.15, 0.06),
            white: D65,
            transfer: TransferFunction::Gamma(563.0 / 256.0),
        }
    }

    /// Rec.2020 / BT.2100: the UHD/HDR container. Its primaries are
    /// (nearly) single wavelengths: 630 nm, 532 nm and 467 nm.
    pub fn rec2020() -> RgbSpace {
        RgbSpace {
            name: "Rec.2020",
            red: Xy::new(0.708, 0.292),
            green: Xy::new(0.170, 0.797),
            blue: Xy::new(0.131, 0.046),
            white: D65,
            transfer: TransferFunction::Gamma(2.4),
        }
    }

    /// The reference spaces shown in the UI, smallest to largest.
    pub fn references() -> Vec<RgbSpace> {
        vec![
            RgbSpace::srgb(),
            RgbSpace::display_p3(),
            RgbSpace::adobe_rgb(),
            RgbSpace::rec2020(),
        ]
    }

    /// The matrix from *linear* RGB (white = 1,1,1 → Y = 1) to XYZ.
    ///
    /// Derivation: each primary contributes XYZ in the direction of its xy.
    /// We find how much of each (S_r, S_g, S_b) is needed so that 1,1,1 adds
    /// up exactly to the white point with Y = 1.
    pub fn rgb_to_xyz(&self) -> Mat3 {
        let col = |c: Xy| c.to_xyz(1.0).to_array();
        let p = Mat3::from_columns(col(self.red), col(self.green), col(self.blue));
        let w = self.white.to_xyz(1.0).to_array();
        let s = p
            .inverse()
            .expect("primaries of a real color space are not collinear")
            .apply(w);
        p * Mat3::diagonal(s)
    }

    /// The matrix from XYZ (white Y = 1) to linear RGB.
    pub fn xyz_to_rgb(&self) -> Mat3 {
        self.rgb_to_xyz().inverse().expect("invertible")
    }

    /// Linear RGB of `xyz`, relative to a white of luminance `white_y`.
    /// Components outside 0..=1 mean the color is outside this space.
    pub fn linear_rgb(&self, xyz: Xyz, white_y: f64) -> [f64; 3] {
        self.xyz_to_rgb().apply(xyz.scaled(1.0 / white_y).to_array())
    }

    /// How much of the luminance (or lux) of `xyz` each channel provides. The
    /// three add up to `xyz.y`. Very unequal, because the eye is far more
    /// sensitive to green than to blue.
    pub fn luminance_shares(&self, xyz: Xyz) -> [f64; 3] {
        let of_white = self.rgb_to_xyz().0[1];
        let linear = self.linear_rgb(xyz, 1.0);
        std::array::from_fn(|i| of_white[i] * linear[i])
    }

    /// Whether a chromaticity lies inside this space's gamut triangle.
    pub fn contains(&self, xy: Xy) -> bool {
        // Brightness doesn't matter for "inside the triangle", so use Y = 1.
        let rgb = self.xyz_to_rgb().apply(xy.to_xyz(1.0).to_array());
        rgb.iter().all(|&c| c >= -1e-6)
    }

    /// Area of the gamut triangle in the xy plane.
    pub fn xy_area(&self) -> f64 {
        triangle_area(self.red, self.green, self.blue)
    }
}

/// Area of a triangle in the xy plane (shoelace formula).
pub fn triangle_area(a: Xy, b: Xy, c: Xy) -> f64 {
    0.5 * ((b.x - a.x) * (c.y - a.y) - (c.x - a.x) * (b.y - a.y)).abs()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn srgb_matrix_matches_the_standard() {
        // IEC 61966-2-1 lists the first row as 0.4124 0.3576 0.1805.
        let m = RgbSpace::srgb().rgb_to_xyz();
        assert!((m.0[0][0] - 0.4124).abs() < 1e-3);
        assert!((m.0[0][1] - 0.3576).abs() < 1e-3);
        assert!((m.0[1][1] - 0.7152).abs() < 1e-3);
        // White maps to Y = 1.
        let w = m.apply([1.0, 1.0, 1.0]);
        assert!((w[1] - 1.0).abs() < 1e-12);
    }

    #[test]
    fn luminance_shares_add_up() {
        // A warm lamp at 172.2 lux.
        let shares = RgbSpace::srgb().luminance_shares(Xyz { x: 184.501, y: 172.232, z: 65.798 });
        assert!((shares.iter().sum::<f64>() - 172.232).abs() < 1e-9);
        for (got, want) in shares.into_iter().zip([63.8, 105.1, 3.2]) {
            assert!((got - want).abs() < 0.1, "{shares:?}");
        }
    }

    #[test]
    fn transfer_roundtrips() {
        for tf in [
            TransferFunction::Srgb,
            TransferFunction::Gamma(2.2),
            TransferFunction::Pq,
        ] {
            for v in [0.0, 0.01, 0.2, 0.5, 0.9, 1.0] {
                let back = tf.encode(tf.decode(v));
                // PQ cannot represent exactly 0 (its curve starts at ~7e-7).
                assert!((back - v).abs() < 1e-6, "{tf:?} {v} -> {back}");
            }
        }
    }

    #[test]
    fn pq_reference_point() {
        // PQ code 0.5081 ≈ 100 cd/m² (100/10000 = 0.01 relative).
        let l = TransferFunction::Pq.decode(0.5081);
        assert!((l - 0.01).abs() < 0.0002, "{l}");
    }

    #[test]
    fn gamut_containment() {
        let srgb = RgbSpace::srgb();
        let rec2020 = RgbSpace::rec2020();
        assert!(srgb.contains(Xy::new(0.3127, 0.329)));
        assert!(!srgb.contains(rec2020.green));
        assert!(rec2020.contains(srgb.green));
        assert!(rec2020.xy_area() > srgb.xy_area());
    }
}
