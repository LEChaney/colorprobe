//! The CIE 1931 2° standard observer: three curves that describe how an
//! average human eye responds to each wavelength.
//!
//! These "color matching functions" x̄(λ), ȳ(λ), z̄(λ) are the bridge between
//! physics (a spectrum: how much power at each wavelength) and perception
//! (a color). Any two lights that give the same X, Y, Z when weighted by these
//! curves look identical to the standard observer, even if their spectra are
//! completely different. That is called a *metamer*, and it is the whole
//! reason displays can work at all: a display mixes three narrow-ish
//! primaries to create a metamer of the color you asked for.
//!
//! # Accuracy note
//!
//! The official CIE table is 471 rows of numbers. To keep this source
//! readable and free of transcription mistakes, we use the published
//! analytic fit by Wyman, Sloan & Shirley (2013), "Simple Analytic
//! Approximations to the CIE XYZ Color Matching Functions", *JCGT* 2(2).
//! It tracks the official table closely across the visible range, which is
//! fine for teaching and for this app's purposes, but the calibration matrix
//! computed from it can differ slightly from tools that use the exact table.

use super::spectrum::Spectrum;

/// Shortest wavelength we work with (matches the instrument's curves).
pub const START_NM: f64 = 380.0;
/// Longest wavelength we work with.
pub const END_NM: f64 = 730.0;

/// Peak luminous efficacy: 683 lumens per watt at 555 nm. Multiplying
/// ∫ L(λ)·ȳ(λ) dλ (with L in W/(sr·m²·nm)) by this gives cd/m².
pub const LUMINOUS_EFFICACY: f64 = 683.002;

/// A Gaussian with different widths on each side of the peak.
fn lobe(nm: f64, mean: f64, sigma_below: f64, sigma_above: f64) -> f64 {
    let sigma = if nm < mean { sigma_below } else { sigma_above };
    let t = (nm - mean) / sigma;
    (-0.5 * t * t).exp()
}

/// x̄(λ): mostly "reddish", with a second small hump in the blue.
pub fn x_bar(nm: f64) -> f64 {
    1.056 * lobe(nm, 599.8, 37.9, 31.0) + 0.362 * lobe(nm, 442.0, 16.0, 26.7)
        - 0.065 * lobe(nm, 501.1, 20.4, 26.2)
}

/// ȳ(λ): the eye's brightness (luminance) sensitivity, peaking at 555 nm.
pub fn y_bar(nm: f64) -> f64 {
    0.821 * lobe(nm, 568.8, 46.9, 40.5) + 0.286 * lobe(nm, 530.9, 16.3, 31.1)
}

/// z̄(λ): "bluish", nearly zero above 550 nm.
pub fn z_bar(nm: f64) -> f64 {
    1.217 * lobe(nm, 437.0, 11.8, 36.0) + 0.681 * lobe(nm, 459.0, 26.0, 13.8)
}

/// The three color matching functions sampled every 1 nm from 380 to 730 nm.
#[derive(Debug, Clone)]
pub struct Observer {
    pub x: Spectrum,
    pub y: Spectrum,
    pub z: Spectrum,
}

impl Observer {
    /// The CIE 1931 2° observer (analytic fit, see module docs).
    pub fn cie1931() -> Observer {
        Observer {
            x: Spectrum::from_fn(START_NM, END_NM, 1.0, x_bar),
            y: Spectrum::from_fn(START_NM, END_NM, 1.0, y_bar),
            z: Spectrum::from_fn(START_NM, END_NM, 1.0, z_bar),
        }
    }

    /// Relative X, Y, Z of a spectrum (no luminous efficacy scaling).
    pub fn tristimulus(&self, spectrum: &Spectrum) -> [f64; 3] {
        [
            spectrum.integrate_product(&self.x),
            spectrum.integrate_product(&self.y),
            spectrum.integrate_product(&self.z),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn y_bar_peaks_near_555() {
        let obs = Observer::cie1931();
        let peak = obs.y.peak_nm();
        assert!((550.0..=560.0).contains(&peak), "peak at {peak}");
        assert!((y_bar(555.0) - 1.0).abs() < 0.02);
    }

    #[test]
    fn equal_energy_white_is_near_one_third() {
        // An equal-energy spectrum ("illuminant E") has x = y = 1/3 by
        // definition of the CIE system. The analytic fit should be close.
        let obs = Observer::cie1931();
        let flat = Spectrum::from_fn(START_NM, END_NM, 1.0, |_| 1.0);
        let [x, y, z] = obs.tristimulus(&flat);
        let sum = x + y + z;
        assert!((x / sum - 1.0 / 3.0).abs() < 0.005, "x = {}", x / sum);
        assert!((y / sum - 1.0 / 3.0).abs() < 0.005, "y = {}", y / sum);
    }
}
