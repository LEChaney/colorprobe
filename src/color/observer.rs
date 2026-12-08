//! The CIE 1931 2° standard observer: three curves that describe how an
//! average human eye responds to each wavelength.
//!
//! These "color matching functions" x̄(λ), ȳ(λ), z̄(λ) are the bridge between
//! physics (a spectrum: how much power at each wavelength) and perception
//! (a color). Any two lights that give the same X, Y, Z when weighted by these
//! curves look identical to the standard observer, even if their spectra are
//! completely different. That is called a *metamer*, and it is the whole
//! reason displays work at all: a display mixes three primaries to create a
//! metamer of the color you asked for.
//!
//! The data is the standard CIE 1931 2° table at 5 nm intervals
//! (CIE 015 / ISO 11664-1), linearly interpolated to 1 nm, over the
//! instrument's 380–730 nm range.

use super::spectrum::Spectrum;

/// Shortest wavelength we work with (matches the instrument's curves).
pub const START_NM: f64 = 380.0;
/// Longest wavelength we work with.
pub const END_NM: f64 = 730.0;

/// Peak luminous efficacy: 683 lumens per watt at 555 nm. Multiplying
/// ∫ L(λ)·ȳ(λ) dλ (with L in W/(sr·m²·nm)) by this gives cd/m².
pub const LUMINOUS_EFFICACY: f64 = 683.002;

/// CIE 1931 2° observer, 380..=730 nm in 5 nm steps: (x̄, ȳ, z̄).
#[rustfmt::skip]
const CIE1931_5NM: [(f64, f64, f64); 71] = [
    (0.001368, 0.000039, 0.006450), // 380
    (0.002236, 0.000064, 0.010550),
    (0.004243, 0.000120, 0.020050), // 390
    (0.007650, 0.000217, 0.036210),
    (0.014310, 0.000396, 0.067850), // 400
    (0.023190, 0.000640, 0.110200),
    (0.043510, 0.001210, 0.207400), // 410
    (0.077630, 0.002180, 0.371300),
    (0.134380, 0.004000, 0.645600), // 420
    (0.214770, 0.007300, 1.039050),
    (0.283900, 0.011600, 1.385600), // 430
    (0.328500, 0.016840, 1.622960),
    (0.348280, 0.023000, 1.747060), // 440
    (0.348060, 0.029800, 1.782600),
    (0.336200, 0.038000, 1.772110), // 450
    (0.318700, 0.048000, 1.744100),
    (0.290800, 0.060000, 1.669200), // 460
    (0.251100, 0.073900, 1.528100),
    (0.195360, 0.090980, 1.287640), // 470
    (0.142100, 0.112600, 1.041900),
    (0.095640, 0.139020, 0.812950), // 480
    (0.057950, 0.169300, 0.616200),
    (0.032010, 0.208020, 0.465180), // 490
    (0.014700, 0.258600, 0.353300),
    (0.004900, 0.323000, 0.272000), // 500
    (0.002400, 0.407300, 0.212300),
    (0.009300, 0.503000, 0.158200), // 510
    (0.029100, 0.608200, 0.111700),
    (0.063270, 0.710000, 0.078250), // 520
    (0.109600, 0.793200, 0.057250),
    (0.165500, 0.862000, 0.042160), // 530
    (0.225750, 0.914850, 0.029840),
    (0.290400, 0.954000, 0.020300), // 540
    (0.359700, 0.980300, 0.013400),
    (0.433450, 0.994950, 0.008750), // 550
    (0.512050, 1.000000, 0.005750),
    (0.594500, 0.995000, 0.003900), // 560
    (0.678400, 0.978600, 0.002750),
    (0.762100, 0.952000, 0.002100), // 570
    (0.842500, 0.915400, 0.001800),
    (0.916300, 0.870000, 0.001650), // 580
    (0.978600, 0.816300, 0.001400),
    (1.026300, 0.757000, 0.001100), // 590
    (1.056700, 0.694900, 0.001000),
    (1.062200, 0.631000, 0.000800), // 600
    (1.045600, 0.566800, 0.000600),
    (1.002600, 0.503000, 0.000340), // 610
    (0.938400, 0.441200, 0.000240),
    (0.854450, 0.381000, 0.000190), // 620
    (0.751400, 0.321000, 0.000100),
    (0.642400, 0.265000, 0.000050), // 630
    (0.541900, 0.217000, 0.000030),
    (0.447900, 0.175000, 0.000020), // 640
    (0.360800, 0.138200, 0.000010),
    (0.283500, 0.107000, 0.000000), // 650
    (0.218700, 0.081600, 0.000000),
    (0.164900, 0.061000, 0.000000), // 660
    (0.121200, 0.044580, 0.000000),
    (0.087400, 0.032000, 0.000000), // 670
    (0.063600, 0.023200, 0.000000),
    (0.046770, 0.017000, 0.000000), // 680
    (0.032900, 0.011920, 0.000000),
    (0.022700, 0.008210, 0.000000), // 690
    (0.015840, 0.005723, 0.000000),
    (0.011359, 0.004102, 0.000000), // 700
    (0.008111, 0.002929, 0.000000),
    (0.005790, 0.002091, 0.000000), // 710
    (0.004109, 0.001484, 0.000000),
    (0.002899, 0.001047, 0.000000), // 720
    (0.002049, 0.000740, 0.000000),
    (0.001440, 0.000520, 0.000000), // 730
];

/// The three color matching functions on a 1 nm grid from 380 to 730 nm.
#[derive(Debug, Clone)]
pub struct Observer {
    pub x: Spectrum,
    pub y: Spectrum,
    pub z: Spectrum,
}

impl Observer {
    /// The CIE 1931 2° standard observer.
    pub fn cie1931() -> Observer {
        let column = |pick: fn(&(f64, f64, f64)) -> f64| {
            let coarse = Spectrum::new(START_NM, 5.0, CIE1931_5NM.iter().map(pick).collect());
            Spectrum::from_fn(START_NM, END_NM, 1.0, |nm| coarse.value_at(nm))
        };
        Observer {
            x: column(|r| r.0),
            y: column(|r| r.1),
            z: column(|r| r.2),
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
    fn y_bar_peaks_at_555() {
        let obs = Observer::cie1931();
        assert_eq!(obs.y.peak_nm(), 555.0);
        assert_eq!(obs.y.value_at(555.0), 1.0);
    }

    #[test]
    fn equal_energy_white_is_one_third() {
        // An equal-energy spectrum ("illuminant E") has x = y = 1/3 by
        // definition of the CIE system. Truncating at 380/730 nm costs very
        // little.
        let obs = Observer::cie1931();
        let flat = Spectrum::from_fn(START_NM, END_NM, 1.0, |_| 1.0);
        let [x, y, z] = obs.tristimulus(&flat);
        let sum = x + y + z;
        assert!((x / sum - 1.0 / 3.0).abs() < 2e-4, "x = {}", x / sum);
        assert!((y / sum - 1.0 / 3.0).abs() < 2e-4, "y = {}", y / sum);
    }

    #[test]
    fn table_is_smooth() {
        // Guards against typos in the table: a mistyped digit shows up as a
        // spike in the second difference.
        for col in 0..3 {
            let v: Vec<f64> = CIE1931_5NM
                .iter()
                .map(|r| [r.0, r.1, r.2][col])
                .collect();
            let peak = v.iter().cloned().fold(0.0, f64::max);
            for i in 1..v.len() - 1 {
                let second = (v[i - 1] - 2.0 * v[i] + v[i + 1]).abs();
                assert!(second < 0.08 * peak, "column {col} row {i}: {second}");
            }
        }
    }

    #[test]
    fn known_locus_points() {
        // Published spectral locus chromaticities.
        let obs = Observer::cie1931();
        for (nm, x, y) in [(450.0, 0.1566, 0.0177), (520.0, 0.0743, 0.8338), (600.0, 0.6270, 0.3725)] {
            let (a, b, c) = (obs.x.value_at(nm), obs.y.value_at(nm), obs.z.value_at(nm));
            let s = a + b + c;
            assert!((a / s - x).abs() < 2e-4 && (b / s - y).abs() < 2e-4, "{nm}");
        }
    }
}
