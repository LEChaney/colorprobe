//! Computing the matrix that turns sensor frequencies into XYZ.
//!
//! # Why this is needed at all
//!
//! A colorimeter has three sensors behind colored filters. Ideally those
//! filters would have *exactly* the same spectral shape as the eye's color
//! matching functions x̄, ȳ, z̄. Then sensor readings would be XYZ, for any
//! light whatsoever, after one fixed scale factor.
//!
//! Real filters are only approximately that shape. So the three sensor
//! readings are a *different* weighting of the spectrum than the eye uses,
//! and the best 3×3 matrix from "sensor RGB" to XYZ depends on what spectra
//! you are measuring:
//!
//! * A CCFL-backlit LCD has spiky mercury lines.
//! * A white-LED LCD has a narrow blue spike plus a broad yellow hump.
//! * A QD-OLED has three very narrow peaks.
//!
//! Where the sensor's and the eye's curves disagree, those spectra are
//! weighted differently, so one matrix cannot be right for all of them.
//! Errors of several hundred kelvin in white point are typical when the
//! wrong matrix is used on a narrow-band display.
//!
//! # How the matrix is computed
//!
//! Given sample spectra S₁..Sₙ that represent the display (a CCSS file):
//!
//! 1. For each sample, compute what the eye sees: XYZᵢ = ∫ Sᵢ · (x̄,ȳ,z̄).
//! 2. For each sample, compute what the sensors would read:
//!    RGBᵢ = ∫ Sᵢ · (sensor curves) — possible because the instrument stores
//!    its own sensor curves, measured at the factory.
//! 3. Find the matrix M minimizing Σ |M·RGBᵢ − XYZᵢ|² (least squares).
//!
//! With exactly three samples this is an exact solve. Without a CCSS file,
//! this app (like ArgyllCMS) uses the three sensor curves themselves as the
//! "sample spectra", which gives a reasonable general-purpose matrix but not
//! one tuned to any display.

use thiserror::Error;

use super::matrix::Mat3;
use super::observer::{LUMINOUS_EFFICACY, Observer};
use super::spectrum::Spectrum;
use super::xyz::Xyz;
use crate::device::eeprom::SensorCurves;

#[derive(Debug, Error, PartialEq)]
pub enum CalibrationError {
    #[error("need at least 3 sample spectra, got {0}")]
    TooFewSamples(usize),
    #[error("the sample spectra are too similar to determine a matrix")]
    Degenerate,
}

/// Where a calibration matrix came from, for display to the user.
#[derive(Debug, Clone, PartialEq)]
pub enum CalibrationSource {
    /// No display information: generic matrix from the sensor curves.
    Generic,
    /// Tuned to the spectra in a CCSS file.
    Ccss { display: String, technology: String },
}

/// A sensor-frequency → XYZ (cd/m²) matrix plus its provenance.
#[derive(Debug, Clone, PartialEq)]
pub struct Calibration {
    pub matrix: Mat3,
    pub source: CalibrationSource,
    /// Root-mean-square error of the fit over the sample spectra, as a
    /// fraction of mean luminance. Zero for an exact (3-sample) fit.
    pub fit_rms: f64,
}

impl Calibration {
    /// Apply the matrix to three sensor frequencies.
    pub fn to_xyz(&self, hz: [f64; 3]) -> Xyz {
        Xyz::from_array(self.matrix.apply(hz))
    }

    /// The generic calibration (no display information).
    pub fn generic(sensors: &SensorCurves, observer: &Observer) -> Result<Calibration, CalibrationError> {
        let samples: Vec<Spectrum> = sensors.as_array().into_iter().cloned().collect();
        let (matrix, fit_rms) = fit_matrix(sensors, observer, &samples)?;
        Ok(Calibration {
            matrix,
            source: CalibrationSource::Generic,
            fit_rms,
        })
    }

    /// A calibration tuned to the given display spectra.
    pub fn from_spectra(
        sensors: &SensorCurves,
        observer: &Observer,
        samples: &[Spectrum],
        source: CalibrationSource,
    ) -> Result<Calibration, CalibrationError> {
        let (matrix, fit_rms) = fit_matrix(sensors, observer, samples)?;
        Ok(Calibration {
            matrix,
            source,
            fit_rms,
        })
    }
}

/// What the three sensors would read (Hz) for spectral radiance `s` given in
/// mW/(sr·m²·nm).
pub fn sensor_response(sensors: &SensorCurves, s: &Spectrum) -> [f64; 3] {
    sensors.as_array().map(|curve| s.integrate_product(curve))
}

/// Absolute XYZ in cd/m² for spectral radiance `s` in mW/(sr·m²·nm).
pub fn absolute_xyz(observer: &Observer, s: &Spectrum) -> Xyz {
    // 683 lm/W, and our radiance unit is milliwatts: × 683/1000.
    Xyz::from_array(observer.tristimulus(s)).scaled(LUMINOUS_EFFICACY / 1000.0)
}

/// Least-squares fit of M in XYZ = M · RGB over the samples.
fn fit_matrix(
    sensors: &SensorCurves,
    observer: &Observer,
    samples: &[Spectrum],
) -> Result<(Mat3, f64), CalibrationError> {
    if samples.len() < 3 {
        return Err(CalibrationError::TooFewSamples(samples.len()));
    }
    let rgb: Vec<[f64; 3]> = samples.iter().map(|s| sensor_response(sensors, s)).collect();
    let xyz: Vec<[f64; 3]> = samples
        .iter()
        .map(|s| absolute_xyz(observer, s).to_array())
        .collect();

    // Normal equations: M = (Σ xyzᵢ rgbᵢᵀ) · (Σ rgbᵢ rgbᵢᵀ)⁻¹.
    let outer = |a: &[f64; 3], b: &[f64; 3]| Mat3(std::array::from_fn(|r| std::array::from_fn(|c| a[r] * b[c])));
    let add = |a: Mat3, b: Mat3| Mat3(std::array::from_fn(|r| std::array::from_fn(|c| a.0[r][c] + b.0[r][c])));
    let zero = Mat3([[0.0; 3]; 3]);
    let rr = rgb.iter().fold(zero, |acc, v| add(acc, outer(v, v)));
    let xr = xyz.iter().zip(&rgb).fold(zero, |acc, (x, v)| add(acc, outer(x, v)));
    let matrix = xr * rr.inverse().ok_or(CalibrationError::Degenerate)?;

    // Fit quality: RMS of the XYZ error relative to mean Y.
    let mean_y = xyz.iter().map(|x| x[1].abs()).sum::<f64>() / xyz.len() as f64;
    let sq_err: f64 = rgb
        .iter()
        .zip(&xyz)
        .map(|(v, x)| {
            let p = matrix.apply(*v);
            (0..3).map(|i| (p[i] - x[i]).powi(2)).sum::<f64>()
        })
        .sum();
    let fit_rms = if mean_y > 0.0 {
        (sq_err / (3 * xyz.len()) as f64).sqrt() / mean_y
    } else {
        0.0
    };
    Ok((matrix, fit_rms))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::observer::{END_NM, START_NM};

    /// A gaussian bump, handy for fake sensors and fake displays.
    fn bump(center: f64, width: f64, height: f64) -> Spectrum {
        Spectrum::from_fn(START_NM, END_NM, 1.0, |nm| {
            height * (-0.5 * ((nm - center) / width).powi(2)).exp()
        })
    }

    fn fake_sensors() -> SensorCurves {
        SensorCurves {
            red: bump(600.0, 35.0, 10.0),
            green: bump(545.0, 40.0, 10.0),
            blue: bump(450.0, 25.0, 15.0),
        }
    }

    #[test]
    fn exact_fit_reproduces_samples() {
        let obs = Observer::cie1931();
        let sensors = fake_sensors();
        let display = [bump(620.0, 15.0, 1.0), bump(530.0, 20.0, 1.0), bump(460.0, 10.0, 1.0)];
        let cal = Calibration::from_spectra(&sensors, &obs, &display, CalibrationSource::Generic).unwrap();
        assert!(cal.fit_rms < 1e-9);
        for s in &display {
            let got = cal.to_xyz(sensor_response(&sensors, s));
            let want = absolute_xyz(&obs, s);
            assert!((got.y - want.y).abs() < 1e-9 * want.y.max(1.0));
        }
    }

    #[test]
    fn matched_calibration_beats_generic_on_narrowband_display() {
        // The point of CCSS: on a display with narrow primaries, a matrix
        // fitted to that display measures its white more accurately than the
        // generic one.
        let obs = Observer::cie1931();
        let sensors = fake_sensors();
        let primaries = [bump(630.0, 8.0, 1.0), bump(532.0, 10.0, 1.0), bump(467.0, 8.0, 1.0)];
        let white = Spectrum::new(
            START_NM,
            1.0,
            (0..primaries[0].values().len())
                .map(|i| primaries.iter().map(|p| p.values()[i]).sum())
                .collect(),
        );
        let truth = absolute_xyz(&obs, &white).xy().unwrap();
        let generic = Calibration::generic(&sensors, &obs).unwrap();
        let matched = Calibration::from_spectra(&sensors, &obs, &primaries, CalibrationSource::Generic).unwrap();
        let reading = sensor_response(&sensors, &white);
        let err = |c: &Calibration| {
            let xy = c.to_xyz(reading).xy().unwrap();
            ((xy.x - truth.x).powi(2) + (xy.y - truth.y).powi(2)).sqrt()
        };
        assert!(err(&matched) < 1e-9);
        assert!(err(&generic) > 1e-3, "generic error {}", err(&generic));
    }

    #[test]
    fn too_few_samples() {
        let obs = Observer::cie1931();
        let r = Calibration::from_spectra(&fake_sensors(), &obs, &[bump(500.0, 10.0, 1.0)], CalibrationSource::Generic);
        assert_eq!(r.unwrap_err(), CalibrationError::TooFewSamples(1));
    }
}
