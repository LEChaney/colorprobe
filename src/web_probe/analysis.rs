//! Making sense of web probe measurements: which tone curve a device uses
//! for SDR content, and how faithfully it reproduces PQ (HDR) luminance.

use crate::color::rgb_space::TransferFunction;

/// How well one tone curve explains a gray ramp.
#[derive(Debug, Clone, PartialEq)]
pub struct ToneFit {
    pub name: String,
    /// Root-mean-square error in stops (log₂ of measured ÷ predicted).
    pub error_stops: f64,
}

/// BT.1886: a 2.4 power that builds in the display's real black and white.
pub fn bt1886(v: f64, black: f64, white: f64) -> f64 {
    let g = 2.4;
    let (lw, lb) = (white.powf(1.0 / g), black.max(0.0).powf(1.0 / g));
    let a = (lw - lb).powf(g);
    let b = lb / (lw - lb);
    a * (v + b).max(0.0).powf(g)
}

/// Lowest signal used for fitting: below it the readings are mostly the
/// display's black and instrument noise.
const MIN_SIGNAL: f64 = 0.02;

fn rms_stops(points: &[(f64, f64)], predict: impl Fn(f64) -> f64) -> f64 {
    let errs: Vec<f64> = points
        .iter()
        .filter(|(v, y)| *v >= MIN_SIGNAL && *v < 1.0 && *y > 0.0)
        .map(|(v, y)| (y / predict(*v).max(1e-9)).log2())
        .collect();
    if errs.is_empty() {
        return f64::NAN;
    }
    (errs.iter().map(|e| e * e).sum::<f64>() / errs.len() as f64).sqrt()
}

/// Compare a measured gray ramp — (signal 0..1, luminance) — against the
/// usual candidate curves. `black` and `white` are the luminances at signal
/// 0 and 1. Power curves add the black on top (light leaks through as well),
/// BT.1886 bends to meet it. Sorted best first.
pub fn tone_fits(points: &[(f64, f64)], black: f64, white: f64) -> Vec<ToneFit> {
    let span = (white - black).max(1e-9);
    let added = |f: TransferFunction| move |v: f64| black + span * f.decode(v);
    let mut fits = vec![
        ToneFit { name: "piecewise sRGB".into(), error_stops: rms_stops(points, added(TransferFunction::Srgb)) },
        ToneFit { name: "gamma 2.2".into(), error_stops: rms_stops(points, added(TransferFunction::Gamma(2.2))) },
        ToneFit { name: "gamma 2.4".into(), error_stops: rms_stops(points, added(TransferFunction::Gamma(2.4))) },
        ToneFit { name: "BT.1886".into(), error_stops: rms_stops(points, |v| bt1886(v, black, white)) },
    ];
    fits.sort_by(|a, b| a.error_stops.total_cmp(&b.error_stops));
    fits
}

/// The pure power (with black added) that best explains the ramp.
pub fn best_gamma(points: &[(f64, f64)], black: f64, white: f64) -> f64 {
    let span = (white - black).max(1e-9);
    (140..=320)
        .map(|g| f64::from(g) / 100.0)
        .min_by(|a, b| {
            let e = |g: f64| rms_stops(points, |v| black + span * v.powf(g));
            e(*a).total_cmp(&e(*b))
        })
        .unwrap_or(2.2)
}

/// One step of a PQ luminance ladder.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PqStep {
    pub requested: f64,
    pub measured: f64,
}

/// What a PQ ladder shows.
#[derive(Debug, Clone, PartialEq)]
pub struct PqSummary {
    /// Brightest reading.
    pub peak: f64,
    /// Highest requested level up to which every step is within ±10%.
    pub tracks_to: Option<f64>,
    /// Does anything get brighter than SDR white? If not, the browser or
    /// display is showing HDR images as SDR.
    pub hdr_active: bool,
    /// Measured ÷ requested, typical over 25–203 cd/m². 1 means absolute
    /// PQ; less means the device scales HDR to its current brightness.
    pub scale: f64,
    /// Highest requested level up to which every step (from 5 cd/m²) is
    /// within ±10% of the *scaled* request.
    pub tracks_scaled_to: Option<f64>,
    /// Peak ÷ SDR white: how many times brighter than SDR white HDR gets.
    pub headroom: f64,
}

pub fn summarize_pq(steps: &[PqStep], sdr_white: f64) -> PqSummary {
    let peak = steps.iter().map(|s| s.measured).fold(0.0, f64::max);
    let tracks = |scale: f64| {
        let mut to = None;
        for s in steps.iter().filter(|s| s.requested >= 5.0) {
            if (s.measured / (s.requested * scale) - 1.0).abs() <= 0.10 {
                to = Some(s.requested);
            } else {
                break;
            }
        }
        to
    };
    let mut ratios: Vec<f64> = steps
        .iter()
        .filter(|s| (25.0..=203.0).contains(&s.requested))
        .map(|s| s.measured / s.requested)
        .collect();
    ratios.sort_by(f64::total_cmp);
    let scale = ratios.get(ratios.len() / 2).copied().unwrap_or(1.0);
    PqSummary {
        peak,
        tracks_to: tracks(1.0),
        hdr_active: peak > sdr_white * 1.25,
        scale,
        tracks_scaled_to: tracks(scale),
        headroom: peak / sdr_white.max(1e-6),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ramp(f: impl Fn(f64) -> f64) -> Vec<(f64, f64)> {
        [0.0, 0.02, 0.04, 0.06, 0.1, 0.13, 0.19, 0.25, 0.38, 0.5, 0.63, 0.75, 0.88, 1.0].iter().map(|&v| (v, f(v))).collect()
    }

    #[test]
    fn tells_piecewise_from_gamma_22() {
        let (black, white) = (0.05, 200.0);
        let srgb = ramp(|v| black + (white - black) * TransferFunction::Srgb.decode(v));
        assert_eq!(tone_fits(&srgb, black, white)[0].name, "piecewise sRGB");
        let g22 = ramp(|v| black + (white - black) * v.powf(2.2));
        assert_eq!(tone_fits(&g22, black, white)[0].name, "gamma 2.2");
        assert!((best_gamma(&g22, black, white) - 2.2).abs() < 0.011);
        let b = ramp(|v| bt1886(v, 0.3, 120.0));
        assert_eq!(tone_fits(&b, 0.3, 120.0)[0].name, "BT.1886");
    }

    #[test]
    fn pq_summary() {
        let steps: Vec<PqStep> = [10.0, 100.0, 400.0, 800.0, 1000.0]
            .iter()
            .map(|&r| PqStep { requested: r, measured: f64::min(r, 600.0) })
            .collect();
        let s = summarize_pq(&steps, 160.0);
        assert_eq!(s.tracks_to, Some(400.0));
        assert_eq!(s.peak, 600.0);
        assert!(s.hdr_active);
    }
}
