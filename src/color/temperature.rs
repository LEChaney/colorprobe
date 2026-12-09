//! Color temperature and white points.
//!
//! A hot object glows with a spectrum fixed by its temperature alone
//! (Planck's law). Cool-ish (≈2000 K) glows orange, ≈6500 K looks neutral to
//! daylight-adapted eyes, and hotter looks bluish. Plotting those colors on
//! the chromaticity diagram gives the **Planckian locus**.
//!
//! * **CCT** (correlated color temperature) of a light is the temperature of
//!   the black body whose color is closest to it (measured in the CIE 1960
//!   uv plane, by convention).
//! * **Duv** is how far the light sits off that curve: positive is greenish,
//!   negative is magenta/pinkish. A good display white has |Duv| < 0.003.
//! * **Daylight illuminants** (D50, D55, D65, ...) are *not* black bodies.
//!   They are standardized averages of measured real daylight spectra, which
//!   sit slightly above (greener than) the Planckian locus. D65 is "average
//!   noon daylight, ≈6504 K" and is the white of sRGB, Rec.709, Rec.2020 and
//!   Display P3.

use super::observer::{END_NM, Observer, START_NM};
use super::spectrum::Spectrum;
use super::xyz::{Uv, Xy};

/// The D65 white point used by sRGB, Rec.709, Rec.2020 and Display P3
/// (the 4-digit value written in those standards).
pub const D65: Xy = Xy::new(0.3127, 0.3290);
/// D50, the white point of print workflows and ICC profile connection space.
pub const D50: Xy = Xy::new(0.3457, 0.3585);
/// Equal-energy white: the same power at every wavelength. X = Y = Z.
pub const E: Xy = Xy::new(1.0 / 3.0, 1.0 / 3.0);
/// CIE illuminant A: a 2856 K incandescent lamp.
pub const ILLUMINANT_A: Xy = Xy::new(0.44757, 0.40745);
/// The DCI-P3 cinema projector white (greenish, not a daylight).
pub const DCI_WHITE: Xy = Xy::new(0.314, 0.351);

/// Black-body spectral radiance at `nm` for temperature `kelvin` (Planck's law),
/// in arbitrary units.
pub fn planck(nm: f64, kelvin: f64) -> f64 {
    const C2: f64 = 1.438_776_877e-2; // second radiation constant, m·K
    let m = nm * 1e-9;
    1.0 / (m.powi(5) * ((C2 / (m * kelvin)).exp() - 1.0))
}

/// The spectrum of a black body at `kelvin`, normalized to peak 1.
pub fn blackbody_spectrum(kelvin: f64) -> Spectrum {
    let s = Spectrum::from_fn(START_NM, END_NM, 1.0, |nm| planck(nm, kelvin));
    let peak = s.values().iter().cloned().fold(0.0, f64::max);
    s.scaled(1.0 / peak)
}

/// CIE 1960 uv (not u′v′): v = 2/3 · v′.
fn uv1960(xy: Xy) -> (f64, f64) {
    let Uv { u, v } = xy.to_uv();
    (u, v * 2.0 / 3.0)
}

/// Chromaticity of a black body at `kelvin` according to `observer`.
pub fn planckian_xy(observer: &Observer, kelvin: f64) -> Xy {
    let [x, y, z] = observer.tristimulus(&blackbody_spectrum(kelvin));
    let sum = x + y + z;
    Xy::new(x / sum, y / sum)
}

/// Chromaticity of CIE daylight at a given CCT (the "D-series" formula,
/// valid from 4000 K to 25000 K). D65 ≈ `daylight_xy(6504.0)`.
pub fn daylight_xy(kelvin: f64) -> Xy {
    let t = kelvin;
    let x = if t <= 7000.0 {
        0.244063 + 0.09911e3 / t + 2.9678e6 / t.powi(2) - 4.6070e9 / t.powi(3)
    } else {
        0.237040 + 0.24748e3 / t + 1.9018e6 / t.powi(2) - 2.0064e9 / t.powi(3)
    };
    let y = -3.0 * x * x + 2.870 * x - 0.275;
    Xy::new(x, y)
}

/// Correlated color temperature and Duv of a chromaticity.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Cct {
    pub kelvin: f64,
    /// Signed distance from the Planckian locus in CIE 1960 uv.
    /// Positive = above the locus (greenish), negative = below (pinkish).
    pub duv: f64,
}

/// Find the CCT by searching the Planckian locus for the closest point.
///
/// Returns `None` far from the locus (|Duv| > 0.05), where "color
/// temperature" stops being meaningful — a saturated red has no CCT.
pub fn cct(observer: &Observer, xy: Xy) -> Option<Cct> {
    let (u, v) = uv1960(xy);
    let dist = |k: f64| {
        let (pu, pv) = uv1960(planckian_xy(observer, k));
        ((u - pu).powi(2) + (v - pv).powi(2)).sqrt()
    };

    // Search in mireds (1e6 / K), where the locus is spaced more evenly.
    // Coarse scan, then golden-section refinement.
    let (lo_mired, hi_mired) = (1e6 / 25_000.0, 1e6 / 1_000.0);
    let steps = 200;
    let step = (hi_mired - lo_mired) / steps as f64;
    let best = (0..=steps)
        .map(|i| lo_mired + i as f64 * step)
        .min_by(|a, b| dist(1e6 / a).total_cmp(&dist(1e6 / b)))?;

    let (mut a, mut b) = ((best - step).max(lo_mired), (best + step).min(hi_mired));
    let phi = 0.5 * (5f64.sqrt() - 1.0);
    for _ in 0..60 {
        let c = b - phi * (b - a);
        let d = a + phi * (b - a);
        if dist(1e6 / c) < dist(1e6 / d) {
            b = d;
        } else {
            a = c;
        }
    }
    let mired = 0.5 * (a + b);
    // Closest point at the end of the search range: the color is beyond
    // where CCT is defined (e.g. a deep red near "1000 K").
    if mired <= lo_mired + 1e-6 || mired >= hi_mired - 1e-6 {
        return None;
    }
    let kelvin = 1e6 / mired;
    let (pu, pv) = uv1960(planckian_xy(observer, kelvin));
    let magnitude = ((u - pu).powi(2) + (v - pv).powi(2)).sqrt();
    if magnitude > 0.05 {
        return None;
    }
    // Sign: compare against a slightly cooler point to know which side of the
    // curve (with the locus traversed from hot to cool) the point is on.
    let (qu, qv) = uv1960(planckian_xy(observer, kelvin * 0.99));
    let cross = (qu - pu) * (v - pv) - (qv - pv) * (u - pu);
    Some(Cct {
        kelvin,
        duv: magnitude.copysign(cross),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn d65_is_about_6500k_and_slightly_green() {
        let obs = Observer::cie1931();
        let c = cct(&obs, D65).unwrap();
        // Exact CIE table gives ≈6504 K, Duv ≈ +0.0032. The analytic observer
        // lands close to that.
        assert!((c.kelvin - 6504.0).abs() < 120.0, "{c:?}");
        assert!(c.duv > 0.0 && c.duv < 0.006, "{c:?}");
    }

    #[test]
    fn blackbody_has_zero_duv() {
        let obs = Observer::cie1931();
        let xy = planckian_xy(&obs, 3000.0);
        let c = cct(&obs, xy).unwrap();
        assert!((c.kelvin - 3000.0).abs() < 5.0, "{c:?}");
        assert!(c.duv.abs() < 1e-4);
    }

    #[test]
    fn saturated_colors_have_no_cct() {
        let obs = Observer::cie1931();
        assert!(cct(&obs, Xy::new(0.17, 0.797)).is_none()); // Rec.2020 green
        assert!(cct(&obs, Xy::new(0.708, 0.292)).is_none()); // Rec.2020 red
    }

    #[test]
    fn daylight_formula_hits_d65() {
        let xy = daylight_xy(6504.0);
        assert!((xy.x - 0.3127).abs() < 0.0005);
        assert!((xy.y - 0.3290).abs() < 0.0005);
    }
}
