//! CIE XYZ and the chromaticity coordinates derived from it.
//!
//! * **XYZ** — three numbers describing a light as the standard observer sees
//!   it. **Y is luminance** (brightness, in cd/m² a.k.a. "nits" when
//!   measured absolutely). X and Z carry the color information.
//! * **xy** — XYZ with the brightness divided out: `x = X/(X+Y+Z)`,
//!   `y = Y/(X+Y+Z)`. Two lights with the same xy have the same *color*
//!   (hue and saturation) and differ only in brightness. This is the
//!   coordinate system of the familiar horseshoe diagram.
//! * **u′v′** — a stretched version of xy (CIE 1976 UCS) in which equal
//!   distances are closer to equal *perceived* differences. Use it to judge
//!   "how far off" two colors are: Δu′v′ ≈ 0.004 is about a just noticeable
//!   difference for side-by-side whites.

/// A CIE XYZ tristimulus value. In this app Y is in cd/m² (nits).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Xyz {
    pub x: f64,
    pub y: f64,
    pub z: f64,
}

/// CIE 1931 xy chromaticity.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Xy {
    pub x: f64,
    pub y: f64,
}

/// CIE 1976 u′v′ chromaticity.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Uv {
    pub u: f64,
    pub v: f64,
}

impl Xyz {
    pub const fn new(x: f64, y: f64, z: f64) -> Xyz {
        Xyz { x, y, z }
    }

    pub fn from_array(a: [f64; 3]) -> Xyz {
        Xyz::new(a[0], a[1], a[2])
    }

    pub fn to_array(self) -> [f64; 3] {
        [self.x, self.y, self.z]
    }

    /// Luminance in cd/m² (just Y, named for readability).
    pub fn luminance(self) -> f64 {
        self.y
    }

    /// Chromaticity, or `None` for black (no light means no color).
    pub fn xy(self) -> Option<Xy> {
        let sum = self.x + self.y + self.z;
        (sum > 1e-12).then(|| Xy {
            x: self.x / sum,
            y: self.y / sum,
        })
    }

    /// u′v′ chromaticity, or `None` for black.
    pub fn uv(self) -> Option<Uv> {
        let d = self.x + 15.0 * self.y + 3.0 * self.z;
        (d > 1e-12).then(|| Uv {
            u: 4.0 * self.x / d,
            v: 9.0 * self.y / d,
        })
    }

    pub fn scaled(self, k: f64) -> Xyz {
        Xyz::new(self.x * k, self.y * k, self.z * k)
    }
}

impl Xy {
    pub const fn new(x: f64, y: f64) -> Xy {
        Xy { x, y }
    }

    /// The XYZ with this chromaticity and luminance `y_lum`.
    pub fn to_xyz(self, y_lum: f64) -> Xyz {
        if self.y.abs() < 1e-12 {
            return Xyz::default();
        }
        Xyz::new(
            self.x * y_lum / self.y,
            y_lum,
            (1.0 - self.x - self.y) * y_lum / self.y,
        )
    }

    pub fn to_uv(self) -> Uv {
        let d = -2.0 * self.x + 12.0 * self.y + 3.0;
        Uv {
            u: 4.0 * self.x / d,
            v: 9.0 * self.y / d,
        }
    }
}

impl Uv {
    /// Distance in the u′v′ plane: a rough "how different do these colors
    /// look" score that ignores brightness.
    pub fn distance(self, other: Uv) -> f64 {
        ((self.u - other.u).powi(2) + (self.v - other.v).powi(2)).sqrt()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xy_roundtrip() {
        let c = Xyz::new(95.047, 100.0, 108.883); // D65 white, Y = 100
        let xy = c.xy().unwrap();
        assert!((xy.x - 0.3127).abs() < 1e-4);
        assert!((xy.y - 0.3290).abs() < 1e-4);
        let back = xy.to_xyz(100.0);
        assert!((back.x - c.x).abs() < 1e-9);
        assert!((back.z - c.z).abs() < 1e-9);
    }

    #[test]
    fn uv_from_xy_matches_uv_from_xyz() {
        let c = Xyz::new(30.0, 20.0, 5.0);
        let a = c.uv().unwrap();
        let b = c.xy().unwrap().to_uv();
        assert!(a.distance(b) < 1e-12);
    }

    #[test]
    fn black_has_no_chromaticity() {
        assert!(Xyz::default().xy().is_none());
    }
}
