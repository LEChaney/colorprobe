//! The color of a light, as paint for a "multiply" layer.
//!
//! A matte surface reflects the light falling on it, averaged over the half
//! sphere above it and weighted by the cosine of the angle. That average is
//! the irradiance, and a flat diffuser measures it for its own orientation.
//! The surface's color is then, per channel and in linear light,
//!
//! ```text
//! lit color = material color × light color
//! ```
//!
//! which is what a multiply layer computes. (Really the product is per
//! wavelength; three channels are the usual approximation.)
//!
//! Paint can't go above 1, so light has to be expressed relative to a
//! "full light" that counts as the brightest.

use super::adaptation::Method;
use super::rgb_space::RgbSpace;
use super::temperature::D65;
use super::xyz::Xyz;

/// How far outside a channel's range still counts as inside (rounding and noise).
const TOLERANCE: f64 = 1e-3;

/// A light's color in one RGB space.
#[derive(Debug, Clone, PartialEq)]
pub struct LightPaint {
    pub space: RgbSpace,
    /// Linear RGB. Can be above 1 for a light brighter than the full light,
    /// and below 0 for a color outside the space.
    linear: [f64; 3],
}

impl LightPaint {
    /// The color of `light` in `space`, where `full` is the light that counts
    /// as the brightest possible.
    ///
    /// * `white_balanced`: `full` becomes neutral white (1, 1, 1), like a
    ///   camera balanced for it or an eye adapted to it.
    /// * Otherwise colors stay as a daylight-balanced (D65) camera sees them,
    ///   and the strongest channel of `full` becomes 1.
    ///
    /// `None` if `full` is too dark to have a color.
    pub fn new(space: RgbSpace, light: Xyz, full: Xyz, white_balanced: bool) -> Option<LightPaint> {
        full.xy()?;
        let linear = if white_balanced {
            let to_d65 = Method::Bradford.matrix(full, D65.to_xyz(1.0));
            space.xyz_to_rgb().apply(to_d65.apply(light.to_array()))
        } else {
            let strongest = space.linear_rgb(full, 1.0).into_iter().fold(0.0, f64::max);
            if strongest <= 0.0 {
                return None;
            }
            space.linear_rgb(light, strongest)
        };
        Some(LightPaint { space, linear })
    }

    /// The same, in the smallest of sRGB, Display P3 and Rec.2020 that can
    /// hold the color (Rec.2020 if none can).
    pub fn smallest_space(light: Xyz, full: Xyz, white_balanced: bool) -> Option<LightPaint> {
        let [srgb, p3, rec2020] = [RgbSpace::srgb(), RgbSpace::display_p3(), RgbSpace::rec2020()]
            .map(|space| LightPaint::new(space, light, full, white_balanced));
        [srgb, p3].into_iter().flatten().find(LightPaint::in_gamut).or(rec2020)
    }

    pub fn in_gamut(&self) -> bool {
        let strongest = self.linear.into_iter().fold(0.0, f64::max);
        self.linear.iter().all(|&c| c >= -TOLERANCE * strongest)
    }

    /// Brighter than the full light, so a multiply layer can't reach it.
    pub fn too_bright(&self) -> bool {
        self.linear.iter().any(|&c| c > 1.0 + TOLERANCE)
    }

    /// Linear values for painting: each clipped to 0..=1.
    pub fn linear(&self) -> [f64; 3] {
        self.linear.map(|c| c.clamp(0.0, 1.0))
    }

    /// The usual 8-bit values, with the space's transfer curve applied.
    pub fn encoded8(&self) -> [u8; 3] {
        self.linear().map(|c| (self.space.transfer.encode(c) * 255.0).round() as u8)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::xyz::Xy;

    const LAMP: Xyz = Xyz { x: 184.08, y: 172.07, z: 65.79 };

    fn srgb(light: Xyz, full: Xyz, balanced: bool) -> LightPaint {
        LightPaint::new(RgbSpace::srgb(), light, full, balanced).unwrap()
    }

    #[test]
    fn warm_lamp_becomes_orange() {
        let paint = srgb(LAMP, LAMP, false);
        assert!(paint.in_gamut() && !paint.too_bright());
        let [r, g, b] = paint.linear();
        assert!((r - 1.0).abs() < 1e-9 && g < 0.6 && b < 0.25, "{r} {g} {b}");
        assert_eq!(paint.encoded8()[0], 255);
    }

    #[test]
    fn daylight_is_white() {
        assert_eq!(srgb(D65.to_xyz(500.0), D65.to_xyz(500.0), false).encoded8(), [255; 3]);
    }

    #[test]
    fn white_balance_makes_the_full_light_white_and_daylight_blue() {
        assert_eq!(srgb(LAMP, LAMP, true).encoded8(), [255; 3]);
        let [r, _, b] = srgb(D65.to_xyz(40.0), LAMP, true).linear();
        assert!(b > r);
    }

    #[test]
    fn half_the_light_is_half_the_linear_value() {
        for balanced in [false, true] {
            let (full, half) = (srgb(LAMP, LAMP, balanced), srgb(LAMP.scaled(0.5), LAMP, balanced));
            for (f, h) in full.linear().into_iter().zip(half.linear()) {
                assert!((h - 0.5 * f).abs() < 1e-9);
            }
        }
        assert!(srgb(LAMP.scaled(2.0), LAMP, false).too_bright());
    }

    #[test]
    fn saturated_light_moves_to_a_wider_space() {
        let name = |light: Xyz| LightPaint::smallest_space(light, light, false).unwrap().space.name;
        assert_eq!(name(LAMP), "sRGB");
        assert_eq!(name(Xy::new(0.67, 0.32).to_xyz(50.0)), "Display P3");
        assert_eq!(name(Xy::new(0.18, 0.76).to_xyz(50.0)), "Rec.2020");
    }

    #[test]
    fn darkness_has_no_paint() {
        let dark = Xyz { x: 0.0, y: 0.0, z: 0.0 };
        assert!(LightPaint::new(RgbSpace::srgb(), dark, dark, false).is_none());
    }
}
