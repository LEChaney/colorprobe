//! What color the app asks the display to show, and what that request means.
//!
//! There are two very different ways for a Windows app to put a color on
//! screen, and the difference matters a lot on a wide-gamut display:
//!
//! * **8-bit, untagged** — the classic path almost every app uses. The values
//!   carry no color space. With Windows *Auto Color Management* (ACM) or HDR
//!   on, Windows assumes they are sRGB and converts them to the panel's own
//!   primaries, so sRGB red stays sRGB red. With ACM off, the values go to the
//!   panel unchanged, and a wide-gamut panel shows them over-saturated.
//! * **scRGB** — 16-bit floating point, linear light, with sRGB's primaries
//!   and white. Values outside 0–1 are allowed, and they are how an app
//!   reaches colors beyond sRGB: Display P3 red is roughly (1.22, −0.04,
//!   −0.02) in scRGB. Windows converts scRGB to whatever the panel can show.
//!
//! [`PatchColor`] covers both paths, plus convenient ways to ask for a Display
//! P3 or Rec.2020 color (which this module converts to scRGB).

use super::rgb_space::RgbSpace;
use super::xyz::{Xy, Xyz};

/// A standard color space a request can be written in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StandardSpace {
    Srgb,
    DisplayP3,
    AdobeRgb,
    Rec2020,
}

impl StandardSpace {
    pub const ALL: [StandardSpace; 4] =
        [StandardSpace::Srgb, StandardSpace::DisplayP3, StandardSpace::AdobeRgb, StandardSpace::Rec2020];

    pub fn rgb_space(self) -> RgbSpace {
        match self {
            StandardSpace::Srgb => RgbSpace::srgb(),
            StandardSpace::DisplayP3 => RgbSpace::display_p3(),
            StandardSpace::AdobeRgb => RgbSpace::adobe_rgb(),
            StandardSpace::Rec2020 => RgbSpace::rec2020(),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            StandardSpace::Srgb => "sRGB",
            StandardSpace::DisplayP3 => "Display P3",
            StandardSpace::AdobeRgb => "Adobe RGB",
            StandardSpace::Rec2020 => "Rec.2020",
        }
    }
}

/// The color another app is believed to show, as the user typed it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct KnownColor {
    pub space: StandardSpace,
    /// Encoded values, 0–1.
    pub rgb: [f64; 3],
    /// Type the values as 0–255 rather than 0–1.
    pub as_8bit: bool,
}

impl Default for KnownColor {
    fn default() -> Self {
        KnownColor { space: StandardSpace::Srgb, rgb: [1.0, 0.0, 0.0], as_8bit: true }
    }
}

impl KnownColor {
    /// What to compare a reading with. sRGB counts as plain 8-bit values,
    /// which is what nearly every app sends.
    pub fn request(&self) -> PatchColor {
        match self.space {
            StandardSpace::Srgb => PatchColor::Untagged8(self.rgb.map(|v| (v * 255.0).round() as u8)),
            space => PatchColor::Encoded { space, rgb: self.rgb },
        }
    }
}

/// The color the patch window shows (or another app is believed to show).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PatchColor {
    /// 8-bit values with no color space attached: the classic path.
    /// Windows treats them as sRGB when ACM or HDR is on.
    Untagged8([u8; 3]),
    /// Encoded (non-linear) values 0–1 in a standard space, sent as scRGB.
    Encoded { space: StandardSpace, rgb: [f64; 3] },
    /// Raw scRGB: linear light, sRGB primaries, 1.0 = SDR white. Values
    /// outside 0–1 ask for colors beyond sRGB.
    ScRgb([f64; 3]),
}

impl Default for PatchColor {
    fn default() -> Self {
        PatchColor::Untagged8([255, 255, 255])
    }
}

impl PatchColor {
    /// Is this sent through the 8-bit untagged path?
    pub fn is_untagged(&self) -> bool {
        matches!(self, PatchColor::Untagged8(_))
    }

    /// Linear-light RGB in the request's own space (1.0 = SDR white), and that space.
    fn linear_in_space(&self) -> ([f64; 3], RgbSpace) {
        match *self {
            PatchColor::Untagged8(rgb) => {
                let srgb = RgbSpace::srgb();
                (rgb.map(|v| srgb.transfer.decode(f64::from(v) / 255.0)), srgb)
            }
            PatchColor::Encoded { space, rgb } => {
                let s = space.rgb_space();
                (rgb.map(|v| s.transfer.decode(v.clamp(0.0, 1.0))), s)
            }
            PatchColor::ScRgb(rgb) => (rgb, RgbSpace::srgb()),
        }
    }

    /// The XYZ this request asks for, relative to SDR white (white has Y = 1).
    /// Untagged values are read as sRGB, as Windows does under ACM and HDR.
    pub fn target_xyz(&self) -> Xyz {
        let (lin, space) = self.linear_in_space();
        Xyz::from_array(space.rgb_to_xyz().apply(lin))
    }

    /// The chromaticity this request asks for (`None` for black).
    pub fn target_xy(&self) -> Option<Xy> {
        self.target_xyz().xy()
    }

    /// The value to write into an scRGB swapchain, before any HDR scaling.
    pub fn to_scrgb(&self) -> [f64; 3] {
        match *self {
            PatchColor::ScRgb(rgb) => rgb,
            _ => {
                let xyz = self.target_xyz();
                RgbSpace::srgb().xyz_to_rgb().apply(xyz.to_array())
            }
        }
    }

    /// The chromaticity left after cutting a color outside sRGB down to sRGB,
    /// channel by channel. `None` if the color fits inside sRGB, or is black.
    pub fn clipped_to_srgb_xy(&self) -> Option<Xy> {
        const ROUNDING: f64 = 1e-3;
        let rgb = self.to_scrgb();
        if rgb.iter().all(|v| (-ROUNDING..=1.0 + ROUNDING).contains(v)) {
            return None;
        }
        let clipped = rgb.map(|v| v.clamp(0.0, 1.0));
        Xyz::from_array(RgbSpace::srgb().rgb_to_xyz().apply(clipped)).xy()
    }

    /// Is the request a neutral gray (including white and black)?
    pub fn is_gray(&self) -> bool {
        let eq = |a: f64, b: f64| (a - b).abs() < 1e-6;
        match *self {
            PatchColor::Untagged8([r, g, b]) => r == g && g == b,
            PatchColor::Encoded { rgb: [r, g, b], .. } | PatchColor::ScRgb([r, g, b]) => eq(r, g) && eq(g, b),
        }
    }

    /// For a gray: the encoded signal level 0–1 (used to work out the
    /// effective gamma). `None` for colors and for raw scRGB, which is linear.
    pub fn encoded_gray_level(&self) -> Option<f64> {
        if !self.is_gray() {
            return None;
        }
        match *self {
            PatchColor::Untagged8([v, ..]) => Some(f64::from(v) / 255.0),
            PatchColor::Encoded { rgb: [v, ..], .. } => Some(v),
            PatchColor::ScRgb(_) => None,
        }
    }

    /// Is this a full white request?
    pub fn is_white(&self) -> bool {
        self.is_gray() && (self.target_xyz().y - 1.0).abs() < 1e-3
    }

    /// A short label such as "RGB 255, 0, 0 (8-bit)" or "Rec.2020 1.00, 0.00, 0.00".
    pub fn label(&self) -> String {
        match *self {
            PatchColor::Untagged8([r, g, b]) => format!("RGB {r}, {g}, {b} (8-bit)"),
            PatchColor::Encoded { space, rgb: [r, g, b] } => format!("{} {r:.2}, {g:.2}, {b:.2}", space.name()),
            PatchColor::ScRgb([r, g, b]) => format!("scRGB {r:.3}, {g:.3}, {b:.3}"),
        }
    }

    /// The name of the space the request is judged against.
    pub fn space_name(&self) -> &'static str {
        match self {
            PatchColor::Untagged8(_) => "sRGB",
            PatchColor::Encoded { space, .. } => space.name(),
            PatchColor::ScRgb(_) => "scRGB",
        }
    }

    /// An approximate 8-bit sRGB swatch for drawing in the UI (clipped).
    pub fn preview_srgb8(&self) -> [u8; 3] {
        let srgb = RgbSpace::srgb();
        self.to_scrgb()
            .map(|v| (srgb.transfer.encode(v.clamp(0.0, 1.0)) * 255.0).round() as u8)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: [f64; 3], b: [f64; 3], tol: f64) -> bool {
        a.iter().zip(b).all(|(x, y)| (x - y).abs() < tol)
    }

    #[test]
    fn srgb_white_is_scrgb_one() {
        assert!(close(PatchColor::Untagged8([255, 255, 255]).to_scrgb(), [1.0; 3], 1e-6));
        assert!(PatchColor::Untagged8([255, 255, 255]).is_white());
    }

    #[test]
    fn p3_red_goes_outside_zero_one_in_scrgb() {
        let c = PatchColor::Encoded {
            space: StandardSpace::DisplayP3,
            rgb: [1.0, 0.0, 0.0],
        };
        let s = c.to_scrgb();
        // Known value: Display P3 red ≈ (1.2249, −0.0420, −0.0196) in linear sRGB.
        assert!(close(s, [1.2249, -0.0420, -0.0196], 2e-3), "{s:?}");
        let xy = c.target_xy().unwrap();
        assert!((xy.x - 0.680).abs() < 1e-3 && (xy.y - 0.320).abs() < 1e-3);
    }

    #[test]
    fn rec2020_red_target() {
        let c = PatchColor::Encoded {
            space: StandardSpace::Rec2020,
            rgb: [1.0, 0.0, 0.0],
        };
        let xy = c.target_xy().unwrap();
        assert!((xy.x - 0.708).abs() < 1e-3 && (xy.y - 0.292).abs() < 1e-3);
        assert!(!c.is_gray());
    }

    #[test]
    fn gray_levels() {
        assert_eq!(PatchColor::Untagged8([51, 51, 51]).encoded_gray_level(), Some(0.2));
        assert_eq!(PatchColor::ScRgb([0.5; 3]).encoded_gray_level(), None);
        assert!((PatchColor::ScRgb([0.5; 3]).target_xyz().y - 0.5).abs() < 1e-9);
    }
}
