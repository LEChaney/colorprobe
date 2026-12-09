//! How different two colors look: CIELAB and the CIEDE2000 color difference.
//!
//! XYZ distances don't match perception: a small step in a dark blue looks
//! far bigger than the same step in a bright green. CIELAB rescales XYZ so
//! that equal distances look roughly equally different, and CIEDE2000 (ΔE₀₀)
//! corrects the remaining unevenness. As a rule of thumb, ΔE₀₀ below 1 is
//! invisible side by side, below 2 is hard to see, and above 3 is obvious.

use super::xyz::Xyz;

/// A CIELAB color: L* lightness (0–100), a* green–red, b* blue–yellow.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Lab {
    pub l: f64,
    pub a: f64,
    pub b: f64,
}

impl Lab {
    /// Convert XYZ to Lab against a reference white (same scale as `xyz`).
    pub fn from_xyz(xyz: Xyz, white: Xyz) -> Lab {
        fn f(t: f64) -> f64 {
            const D: f64 = 6.0 / 29.0;
            if t > D * D * D { t.cbrt() } else { t / (3.0 * D * D) + 4.0 / 29.0 }
        }
        let fx = f(xyz.x / white.x);
        let fy = f(xyz.y / white.y);
        let fz = f(xyz.z / white.z);
        Lab {
            l: 116.0 * fy - 16.0,
            a: 500.0 * (fx - fy),
            b: 200.0 * (fy - fz),
        }
    }

    /// Chroma: distance from neutral gray.
    pub fn chroma(self) -> f64 {
        self.a.hypot(self.b)
    }
}

/// The CIEDE2000 color difference between two Lab colors.
pub fn delta_e_2000(p: Lab, q: Lab) -> f64 {
    let deg = |r: f64| r.to_degrees();
    let rad = |d: f64| d.to_radians();

    let c_bar = (p.chroma() + q.chroma()) / 2.0;
    let g = 0.5 * (1.0 - (c_bar.powi(7) / (c_bar.powi(7) + 25f64.powi(7))).sqrt());
    let a1 = (1.0 + g) * p.a;
    let a2 = (1.0 + g) * q.a;
    let c1 = a1.hypot(p.b);
    let c2 = a2.hypot(q.b);
    let hue = |b: f64, a: f64| if b == 0.0 && a == 0.0 { 0.0 } else { deg(b.atan2(a)).rem_euclid(360.0) };
    let h1 = hue(p.b, a1);
    let h2 = hue(q.b, a2);

    let dl = q.l - p.l;
    let dc = c2 - c1;
    let dh_angle = if c1 * c2 == 0.0 {
        0.0
    } else {
        let d = h2 - h1;
        if d > 180.0 {
            d - 360.0
        } else if d < -180.0 {
            d + 360.0
        } else {
            d
        }
    };
    let dh = 2.0 * (c1 * c2).sqrt() * rad(dh_angle / 2.0).sin();

    let l_bar = (p.l + q.l) / 2.0;
    let c_bar2 = (c1 + c2) / 2.0;
    let h_bar = if c1 * c2 == 0.0 {
        h1 + h2
    } else if (h1 - h2).abs() <= 180.0 {
        (h1 + h2) / 2.0
    } else if h1 + h2 < 360.0 {
        (h1 + h2 + 360.0) / 2.0
    } else {
        (h1 + h2 - 360.0) / 2.0
    };
    let t = 1.0 - 0.17 * rad(h_bar - 30.0).cos() + 0.24 * rad(2.0 * h_bar).cos() + 0.32 * rad(3.0 * h_bar + 6.0).cos()
        - 0.20 * rad(4.0 * h_bar - 63.0).cos();
    let d_theta = 30.0 * (-((h_bar - 275.0) / 25.0).powi(2)).exp();
    let r_c = 2.0 * (c_bar2.powi(7) / (c_bar2.powi(7) + 25f64.powi(7))).sqrt();
    let s_l = 1.0 + 0.015 * (l_bar - 50.0).powi(2) / (20.0 + (l_bar - 50.0).powi(2)).sqrt();
    let s_c = 1.0 + 0.045 * c_bar2;
    let s_h = 1.0 + 0.015 * c_bar2 * t;
    let r_t = -(2.0 * rad(d_theta)).sin() * r_c;

    ((dl / s_l).powi(2) + (dc / s_c).powi(2) + (dh / s_h).powi(2) + r_t * (dc / s_c) * (dh / s_h)).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lab(l: f64, a: f64, b: f64) -> Lab {
        Lab { l, a, b }
    }

    #[test]
    fn sharma_reference_pairs() {
        // From Sharma, Wu & Dalal (2005), the standard CIEDE2000 test data.
        let cases = [
            (lab(50.0, 2.6772, -79.7751), lab(50.0, 0.0, -82.7485), 2.0425),
            (lab(50.0, 3.1571, -77.2803), lab(50.0, 0.0, -82.7485), 2.8615),
            (lab(50.0, 2.5, 0.0), lab(50.0, 0.0, -2.5), 4.3065),
            (lab(50.0, -1.0, 2.0), lab(50.0, 0.0, 0.0), 2.3669),
            (lab(60.2574, -34.0099, 36.2677), lab(60.4626, -34.1751, 39.4387), 1.2644),
            (lab(22.7233, 20.0904, -46.6940), lab(23.0331, 14.9730, -42.5619), 2.0373),
        ];
        for (p, q, expected) in cases {
            let d = delta_e_2000(p, q);
            assert!((d - expected).abs() < 1e-4, "{p:?} {q:?}: {d} vs {expected}");
        }
    }

    #[test]
    fn white_is_l100() {
        let w = Xyz { x: 0.9505, y: 1.0, z: 1.089 };
        let l = Lab::from_xyz(w, w);
        assert!((l.l - 100.0).abs() < 1e-9 && l.a.abs() < 1e-9 && l.b.abs() < 1e-9);
    }
}
