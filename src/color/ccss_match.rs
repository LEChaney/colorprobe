//! Which spectral correction fits this display? A fingerprint test.
//!
//! A colorimeter can't measure a spectrum, but its three sensors do see
//! *something* of the spectrum's shape: how a primary's light splits across
//! the red-, green- and blue-filtered sensors depends on where its energy
//! sits. Two reds with the same color to the eye (a narrow KSF phosphor line
//! versus a broad LED hump) give different sensor ratios.
//!
//! A CCSS file holds example spectra of a display type. For each one we can
//! predict the sensor ratios it would produce. Measuring the panel's own
//! red, green and blue and comparing ratios tells us which file's spectra
//! behave most like this panel. It is evidence, not proof: three sensors see
//! only a blurred view of the spectrum, and two different spectra can share
//! the same ratios. Only a spectrometer measures the real spectrum.

use std::path::{Path, PathBuf};

use super::calibration::{Calibration, sensor_response};
use super::ccss::Ccss;
use super::xyz::Xyz;
use crate::device::eeprom::SensorCurves;

/// How a channel split is written: fractions of the total, summing to 1.
pub type SensorSplit = [f64; 3];

/// Split a sensor reading into fractions. `None` if there is no signal.
pub fn split(hz: [f64; 3]) -> Option<SensorSplit> {
    let total: f64 = hz.iter().sum();
    (total > 0.0 && hz.iter().all(|v| *v >= 0.0)).then(|| hz.map(|v| v / total))
}

/// Distance between two splits, in percentage points of the total signal,
/// with the logarithm of each fraction compared so that the small channels
/// (green and blue for a red primary) count as much as the large one: they
/// carry most of the information about the spectrum's shape.
pub fn split_distance(a: SensorSplit, b: SensorSplit) -> f64 {
    let floor = 1e-4;
    let d2: f64 = a
        .iter()
        .zip(b)
        .map(|(x, y)| (x.max(floor).ln() - y.max(floor).ln()).powi(2))
        .sum();
    d2.sqrt() * 100.0
}

/// How well one CCSS file matches the measured primaries.
#[derive(Debug, Clone, PartialEq)]
pub struct MatchScore {
    /// For red, green and blue: the distance to the closest spectrum in the file.
    pub per_primary: [f64; 3],
    /// Mean of `per_primary`; lower is a better match.
    pub mean: f64,
}

/// Score a CCSS file against measured sensor readings of the panel's native
/// red, green and blue (raw Hz, e.g. from the display check's primaries).
pub fn score(ccss: &Ccss, sensors: &SensorCurves, primaries_hz: [[f64; 3]; 3]) -> Option<MatchScore> {
    let predicted: Vec<SensorSplit> = ccss
        .spectra
        .iter()
        .filter_map(|s| split(sensor_response(sensors, s)))
        .collect();
    if predicted.is_empty() {
        return None;
    }
    let mut per_primary = [0.0; 3];
    for (i, hz) in primaries_hz.iter().enumerate() {
        let measured = split(*hz)?;
        per_primary[i] = predicted
            .iter()
            .map(|p| split_distance(measured, *p))
            .fold(f64::INFINITY, f64::min);
    }
    let mean = per_primary.iter().sum::<f64>() / 3.0;
    Some(MatchScore { per_primary, mean })
}

/// Recover the raw sensor frequencies behind an XYZ reading, by undoing the
/// calibration matrix that produced it.
pub fn raw_from_xyz(calibration: &Calibration, xyz: Xyz) -> Option<[f64; 3]> {
    Some(calibration.matrix.inverse()?.apply(xyz.to_array()))
}

/// One correction file and how well it fits.
#[derive(Debug, Clone)]
pub struct Candidate {
    pub path: PathBuf,
    pub display: String,
    pub technology: String,
    pub score: MatchScore,
}

/// Score every file and sort, best match first. Unreadable files are skipped.
pub fn rank(files: &[PathBuf], sensors: &SensorCurves, primaries_hz: [[f64; 3]; 3]) -> Vec<Candidate> {
    let mut out: Vec<Candidate> = files
        .iter()
        .filter_map(|path| {
            let ccss = Ccss::load(path).ok()?;
            let score = score(&ccss, sensors, primaries_hz)?;
            Some(Candidate {
                path: path.clone(),
                display: ccss.display().to_owned(),
                technology: ccss.technology().to_owned(),
                score,
            })
        })
        .collect();
    out.sort_by(|a, b| a.score.mean.total_cmp(&b.score.mean));
    out
}

/// The file name without extension, for compact lists.
pub fn short_name(path: &Path) -> String {
    path.file_stem().map_or_else(|| path.display().to_string(), |s| s.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identical_splits_have_zero_distance() {
        let a = split([800.0, 98.0, 9.5]).unwrap();
        assert!(split_distance(a, a) < 1e-12);
        // Scaling the reading doesn't change the split.
        let b = split([1600.0, 196.0, 19.0]).unwrap();
        assert!(split_distance(a, b) < 1e-9);
    }

    #[test]
    fn small_channels_matter() {
        let a = split([800.0, 98.0, 9.5]).unwrap();
        let b = split([800.0, 98.0, 19.0]).unwrap();
        assert!(split_distance(a, b) > 50.0);
    }
}
