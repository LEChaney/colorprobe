//! Cone-like spaces and chromatic adaptation.
//!
//! XYZ says which lights *match*; it does not say what color they *look*,
//! because the eye adapts to the white around it. Adaptation is modelled as
//! a gain on each of the three cone types (von Kries). The cones are a
//! linear transform of XYZ, so an adaptation is: go to a cone space with a
//! 3×3 matrix, scale each channel by (new white ÷ old white), come back.
//!
//! Which "cones" to use matters. Real cone fundamentals work; the Bradford
//! space, fitted by Lam (1985) to corresponding-color experiments, has
//! sharper, less overlapping channels and predicts adaptation better. ICC
//! profiles use Bradford. Scaling X, Y and Z directly is the naive version.

use super::difference::Lab;
use super::matrix::Mat3;
use super::xyz::Xyz;

/// Bradford's "sharpened cone" responses from XYZ (Lam 1985).
pub const BRADFORD: Mat3 = Mat3([
    [0.8951, 0.2664, -0.1614],
    [-0.7502, 1.7135, 0.0367],
    [0.0389, -0.0685, 1.0296],
]);

/// Hunt–Pointer–Estevez cone fundamentals (L, M, S) from XYZ, normalized so
/// equal-energy white gives equal responses.
pub const HUNT_POINTER_ESTEVEZ: Mat3 = Mat3([
    [0.38971, 0.68898, -0.07868],
    [-0.22981, 1.18340, 0.04641],
    [0.0, 0.0, 1.0],
]);

/// CIE 1931 RGB (the 700 / 546.1 / 435.8 nm primaries of the original
/// color matching experiments) from XYZ, equal-energy white.
pub const CIE_RGB: Mat3 = Mat3([
    [2.3706743, -0.9000405, -0.4706338],
    [-0.5138850, 1.4253036, 0.0885814],
    [0.0052982, -0.0146949, 1.0093968],
]);

/// How to model the eye adjusting from one white to another.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    /// Scale in Bradford's sharpened cone space (what ICC profiles use).
    Bradford,
    /// Scale real cone responses (von Kries with Hunt–Pointer–Estevez).
    VonKries,
    /// Scale X, Y and Z directly. Simple, and the worst predictor.
    XyzScaling,
}

impl Method {
    pub const ALL: [Method; 3] = [Method::Bradford, Method::VonKries, Method::XyzScaling];

    pub fn label(self) -> &'static str {
        match self {
            Method::Bradford => "Bradford (ICC)",
            Method::VonKries => "von Kries, real cones",
            Method::XyzScaling => "Scale X, Y, Z directly",
        }
    }

    /// The space the scaling happens in.
    pub fn cone_matrix(self) -> Mat3 {
        match self {
            Method::Bradford => BRADFORD,
            Method::VonKries => HUNT_POINTER_ESTEVEZ,
            Method::XyzScaling => Mat3::IDENTITY,
        }
    }

    /// The von Kries gains of each channel for an eye adapted to `white`,
    /// relative to an eye adapted to equal-energy white (E = 1, 1, 1). Each
    /// gain is 1 ÷ that channel's response to the white, so whatever the eye
    /// is adapted to gives equal signals in all three channels.
    pub fn gains(self, white: Xyz) -> [f64; 3] {
        let m = self.cone_matrix();
        let (w, e) = (m.apply(white.to_array()), m.apply(super::temperature::E.to_xyz(1.0).to_array()));
        [e[0] / w[0], e[1] / w[1], e[2] / w[2]]
    }

    /// Names of the channels the scaling happens in.
    pub fn channels(self) -> [&'static str; 3] {
        match self {
            Method::Bradford => ["ρ", "γ", "β"],
            Method::VonKries => ["L", "M", "S"],
            Method::XyzScaling => ["X", "Y", "Z"],
        }
    }

    /// The single 3×3 matrix that adapts XYZ seen under `from` white to how
    /// it would look under `to` white.
    pub fn matrix(self, from: Xyz, to: Xyz) -> Mat3 {
        let m = self.cone_matrix();
        let (a, b) = (m.apply(from.to_array()), m.apply(to.to_array()));
        let scale = Mat3::diagonal([b[0] / a[0], b[1] / a[1], b[2] / a[2]]);
        m.inverse().expect("cone matrices are invertible") * scale * m
    }
}

/// Coordinate systems a color can be plotted in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Coordinates {
    Xyz,
    XyY,
    CieRgb,
    Cones,
    Bradford,
    /// CIELAB, scaled by 1/100 so lightness runs 0..1 like Y.
    Lab,
}

impl Coordinates {
    pub const ALL: [Coordinates; 6] = [
        Coordinates::Xyz,
        Coordinates::XyY,
        Coordinates::CieRgb,
        Coordinates::Cones,
        Coordinates::Bradford,
        Coordinates::Lab,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Coordinates::Xyz => "CIE XYZ",
            Coordinates::XyY => "CIE xyY",
            Coordinates::CieRgb => "CIE 1931 RGB",
            Coordinates::Cones => "Cone responses (LMS)",
            Coordinates::Bradford => "Bradford sharpened cones",
            Coordinates::Lab => "CIELAB (perceptual)",
        }
    }

    pub fn axes(self) -> [&'static str; 3] {
        match self {
            Coordinates::Xyz => ["X", "Y", "Z"],
            Coordinates::XyY => ["x", "Y", "y"],
            Coordinates::CieRgb => ["R", "G", "B"],
            Coordinates::Cones => ["L", "M", "S"],
            Coordinates::Bradford => ["ρ", "γ", "β"],
            Coordinates::Lab => ["a*", "L*", "b*"],
        }
    }

    /// Whether the first and third axes run both ways from a neutral center,
    /// as a* and b* do.
    pub fn has_opposing_axes(self) -> bool {
        self == Coordinates::Lab
    }

    /// Coordinates of an XYZ color in this system. Black has no
    /// chromaticity; in xyY it is placed under `white`. xyY is returned as
    /// (x, Y, y) so luminance is the second, "up" axis like Y in XYZ. Lab is
    /// returned as (a*, L*, b*) / 100, relative to `white` at Y = 1.
    pub fn from_xyz(self, xyz: [f64; 3], white: [f64; 2]) -> [f64; 3] {
        match self {
            Coordinates::Xyz => xyz,
            Coordinates::XyY => {
                let sum = xyz[0] + xyz[1] + xyz[2];
                if sum.abs() < 1e-9 {
                    [white[0], 0.0, white[1]]
                } else {
                    [xyz[0] / sum, xyz[1], xyz[1] / sum]
                }
            }
            Coordinates::CieRgb => CIE_RGB.apply(xyz),
            Coordinates::Cones => HUNT_POINTER_ESTEVEZ.apply(xyz),
            Coordinates::Bradford => BRADFORD.apply(xyz),
            Coordinates::Lab => {
                let white = super::xyz::Xy::new(white[0], white[1]).to_xyz(1.0);
                let lab = Lab::from_xyz(Xyz::from_array(xyz), white);
                [lab.a / 100.0, lab.l / 100.0, lab.b / 100.0]
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::temperature::{D50, D65};

    #[test]
    fn every_method_maps_white_to_white() {
        let (from, to) = (D65.to_xyz(1.0), D50.to_xyz(1.0));
        for m in Method::ALL {
            let got = m.matrix(from, to).apply(from.to_array());
            for (g, w) in got.iter().zip(to.to_array()) {
                assert!((g - w).abs() < 1e-9, "{m:?}");
            }
        }
    }

    #[test]
    fn gains_are_one_for_equal_energy_and_boost_blue_for_warm_light() {
        use crate::color::temperature::{E, ILLUMINANT_A};
        for m in Method::ALL {
            for g in m.gains(E.to_xyz(1.0)) {
                assert!((g - 1.0).abs() < 1e-9);
            }
            assert!(m.gains(ILLUMINANT_A.to_xyz(1.0))[2] > 2.0, "{m:?}");
        }
    }

    #[test]
    fn cie_rgb_of_equal_energy_white_is_neutral() {
        let rgb = CIE_RGB.apply([1.0, 1.0, 1.0]);
        assert!((rgb[0] - rgb[1]).abs() < 1e-3 && (rgb[1] - rgb[2]).abs() < 1e-3, "{rgb:?}");
    }

    #[test]
    fn lab_puts_white_on_top_of_the_neutral_axis() {
        use crate::color::temperature::D65;
        let white = [D65.x, D65.y];
        let lab = Coordinates::Lab.from_xyz(D65.to_xyz(1.0).to_array(), white);
        assert!((lab[1] - 1.0).abs() < 1e-9 && lab[0].abs() < 1e-9 && lab[2].abs() < 1e-9, "{lab:?}");
        // sRGB red: L* 53.2, a* 80.1, b* 67.2.
        let red = Coordinates::Lab.from_xyz([0.4124, 0.2126, 0.0193], white);
        for (got, want) in red.into_iter().zip([0.801, 0.532, 0.672]) {
            assert!((got - want).abs() < 2e-3, "{red:?}");
        }
    }

    #[test]
    fn real_cones_of_equal_energy_white_are_equal() {
        let lms = HUNT_POINTER_ESTEVEZ.apply([1.0, 1.0, 1.0]);
        assert!((lms[0] - lms[1]).abs() < 1e-3 && (lms[1] - lms[2]).abs() < 1e-3, "{lms:?}");
    }
}
