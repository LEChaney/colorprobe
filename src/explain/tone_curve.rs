//! Tone curves: how much light a display gives for each gray level, next to
//! how much it should.
//!
//! * **SDR**: gray codes 0–255 against a percentage of white. The target is
//!   the sRGB curve, or the gamma a calibration aimed for.
//! * **HDR**: absolute luminances, sent as PQ. The target is simply the
//!   luminance asked for.

use crate::color::mhc2_hdr;
use crate::color::patch_color::PatchColor;
use crate::color::rgb_space::TransferFunction;
use crate::color::xyz::Xyz;
use crate::web_probe::analysis::{self, PqStep};

use super::accuracy::{SpaceResult, TestSpace};
use super::reading::{Insight, Tone};

/// The 8-bit gray codes measured for an SDR tone curve, white last. Closer
/// together in the shadows, where the curves in use differ most.
pub const SDR_CODES: [u8; 13] = [8, 15, 26, 38, 51, 77, 102, 128, 153, 179, 204, 230, 255];

/// Deviations up to this much light are hard to see.
const TOLERANCE: f64 = 0.05;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    /// Signal (0–1) to light as a fraction of white, following this curve.
    Sdr(TransferFunction),
    /// cd/m² asked for to cd/m² measured.
    Hdr,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TonePoint {
    /// Signal (0–1), or cd/m² in HDR.
    pub asked: f64,
    /// Light, as a fraction of white or in cd/m².
    pub target: f64,
    pub measured: f64,
    /// The whole reading, in cd/m².
    pub xyz: Xyz,
}

impl TonePoint {
    /// Measured ÷ target light.
    pub fn ratio(&self) -> f64 {
        self.measured / self.target
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ToneCurve {
    pub kind: Kind,
    /// From dark to bright.
    pub points: Vec<TonePoint>,
}

impl ToneCurve {
    /// From (signal, reading) pairs, the last one white.
    pub fn sdr(target: TransferFunction, grays: &[(f64, Xyz)]) -> Option<ToneCurve> {
        let white = grays.last().map(|(_, w)| w.y).filter(|y| *y > 0.0)?;
        let points = grays
            .iter()
            .map(|&(v, xyz)| TonePoint { asked: v, target: target.decode(v), measured: xyz.y / white, xyz })
            .collect();
        Some(ToneCurve { kind: Kind::Sdr(target), points })
    }

    /// From (requested cd/m², reading) pairs.
    pub fn hdr(grays: &[(f64, Xyz)]) -> ToneCurve {
        let points = grays.iter().map(|&(n, xyz)| TonePoint { asked: n, target: n, measured: xyz.y, xyz }).collect();
        ToneCurve { kind: Kind::Hdr, points }
    }

    /// The few grays of an sRGB accuracy test. In HDR mode this shows how
    /// Windows places ordinary apps.
    pub fn from_srgb_test(result: &SpaceResult) -> Option<ToneCurve> {
        (result.space == TestSpace::Srgb8).then(|| ToneCurve::from_test_grays(result)).flatten()
    }

    /// The grays of an accuracy test in any space, against the sRGB curve.
    pub fn from_test_grays(result: &SpaceResult) -> Option<ToneCurve> {
        let mut grays: Vec<TonePoint> = result
            .patches
            .iter()
            .filter(|p| p.patch.gray)
            .map(|p| TonePoint {
                asked: TransferFunction::Srgb.encode(p.target_y),
                target: p.target_y,
                measured: p.measured_y,
                xyz: p.measured,
            })
            .collect();
        grays.sort_by(|a, b| a.asked.total_cmp(&b.asked));
        (!grays.is_empty()).then_some(ToneCurve { kind: Kind::Sdr(TransferFunction::Srgb), points: grays })
    }

    /// A second curve worth comparing with: its name, and its light for `asked`.
    ///
    /// For sRGB that is gamma 2.2, which many monitors follow instead, and
    /// the other way around. For HDR it is PQ at the display's overall level.
    pub fn alternative(&self) -> (String, Box<dyn Fn(f64) -> f64>) {
        match self.kind {
            Kind::Sdr(TransferFunction::Srgb) => ("gamma 2.2".into(), Box::new(|v| v.powf(2.2))),
            Kind::Sdr(_) => ("sRGB curve".into(), Box::new(|v| TransferFunction::Srgb.decode(v))),
            Kind::Hdr => {
                let level = self.hdr_summary().scale;
                (format!("PQ at {:.0}%", level * 100.0), Box::new(move |n| n * level))
            }
        }
    }

    pub fn target(&self, asked: f64) -> f64 {
        match self.kind {
            Kind::Sdr(curve) => curve.decode(asked),
            Kind::Hdr => asked,
        }
    }

    pub fn target_name(&self) -> String {
        match self.kind {
            Kind::Sdr(TransferFunction::Srgb) => "sRGB curve".into(),
            Kind::Sdr(TransferFunction::Gamma(g)) => format!("gamma {g}"),
            Kind::Sdr(TransferFunction::Pq) | Kind::Hdr => "PQ".into(),
        }
    }

    pub fn title(&self) -> &'static str {
        match self.kind {
            Kind::Sdr(_) => "SDR tone curve",
            Kind::Hdr => "HDR tone curve (PQ)",
        }
    }

    fn hdr_summary(&self) -> analysis::PqSummary {
        let steps: Vec<PqStep> =
            self.points.iter().map(|p| PqStep { requested: p.asked, measured: p.measured }).collect();
        analysis::summarize_pq(&steps, 0.0)
    }

    /// The gamma of the pure power curve closest to the readings.
    fn effective_gamma(&self) -> f64 {
        let gammas: Vec<f64> = self
            .points
            .iter()
            .filter(|p| (0.1..0.95).contains(&p.asked) && p.measured > 0.0)
            .map(|p| p.measured.ln() / p.asked.ln())
            .collect();
        gammas.iter().sum::<f64>() / gammas.len().max(1) as f64
    }

    /// What the curve says, in words.
    pub fn summarize(&self) -> Insight {
        match self.kind {
            Kind::Sdr(_) => self.summarize_sdr(),
            Kind::Hdr => self.summarize_hdr(),
        }
    }

    fn summarize_sdr(&self) -> Insight {
        let Some(worst) = self.points.iter().max_by(|a, b| off(a).total_cmp(&off(b))) else {
            return Insight::new(self.title(), "No readings.", Tone::Info);
        };
        let close = off(worst) <= TOLERANCE;
        let name = self.target_name();
        let (other_name, other) = self.alternative();
        let follows_other = !close
            && self.points.iter().all(|p| (p.measured / other(p.asked) - 1.0).abs() <= TOLERANCE);
        let verdict = if close {
            format!("Every gray gives within {:.0}% of the light the {name} asks for.", TOLERANCE * 100.0)
        } else if follows_other {
            format!(
                "The grays follow {other_name} rather than the {name}. That is a normal choice, and expected if the display was calibrated to it. The two differ mostly in the shadows."
            )
        } else {
            format!(
                "The largest deviation from the {name} is at {:.0}% signal: {:.0}% of the light it should give.",
                worst.asked * 100.0,
                worst.ratio() * 100.0
            )
        };
        Insight::new(
            self.title(),
            format!(
                "{verdict} The closest simple gamma is {:.2}. Above the target means grays look lighter than \
                 intended, below means darker.",
                self.effective_gamma()
            ),
            match (close, follows_other) {
                (true, _) => Tone::Good,
                (_, true) => Tone::Info,
                _ => Tone::Warning,
            },
        )
    }

    fn summarize_hdr(&self) -> Insight {
        let sum = self.hdr_summary();
        let reach = sum
            .tracks_scaled_to
            .map_or("It doesn't follow PQ's shape.".to_owned(), |n| format!("It follows PQ's shape (±10%) up to {n:.0} cd/m²."));
        Insight::new(
            self.title(),
            format!(
                "Mid-tones show {:.0}% of the light asked for. {reach} The brightest reading was {:.0} cd/m². PQ asks \
                 for absolute light, so any display falls below the line once it runs out of brightness. Small \
                 highlights can get brighter than this, because the test fills the whole patch window.",
                sum.scale * 100.0,
                sum.peak
            ),
            if sum.tracks_scaled_to.is_some() && (sum.scale - 1.0).abs() <= 0.10 { Tone::Good } else { Tone::Warning },
        )
    }
}

fn off(p: &TonePoint) -> f64 {
    (p.ratio() - 1.0).abs()
}

/// The patches for a tone curve: gray codes in SDR, or with `sdr_white`
/// (cd/m², what scRGB 1.0 means to the patch window) a PQ ladder for HDR.
pub fn patches(sdr_white: Option<f64>) -> Vec<(String, PatchColor)> {
    match sdr_white {
        None => SDR_CODES.iter().map(|&c| (format!("Gray {c}"), PatchColor::Untagged8([c; 3]))).collect(),
        Some(white) => mhc2_hdr::LADDER
            .iter()
            .map(|&n| (format!("HDR gray {n} cd/m²"), PatchColor::ScRgb([n / white; 3])))
            .collect(),
    }
}

/// The tone curve from one reading of each of [`patches`].
pub fn evaluate(hdr: bool, readings: &[Xyz]) -> Option<ToneCurve> {
    if hdr {
        let grays: Vec<(f64, Xyz)> = mhc2_hdr::LADDER.iter().copied().zip(readings.iter().copied()).collect();
        return (grays.len() == mhc2_hdr::LADDER.len()).then(|| ToneCurve::hdr(&grays));
    }
    let grays: Vec<(f64, Xyz)> =
        SDR_CODES.iter().map(|&c| f64::from(c) / 255.0).zip(readings.iter().copied()).collect();
    if grays.len() < SDR_CODES.len() {
        return None;
    }
    ToneCurve::sdr(TransferFunction::Srgb, &grays)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gray(y: f64) -> Xyz {
        Xyz::new(0.95 * y, y, 1.09 * y)
    }

    #[test]
    fn gamma_display_deviates_from_srgb_in_the_shadows() {
        let readings: Vec<Xyz> =
            SDR_CODES.iter().map(|&c| gray(120.0 * (f64::from(c) / 255.0).powf(2.2))).collect();
        let curve = evaluate(false, &readings).unwrap();
        assert!((curve.effective_gamma() - 2.2).abs() < 1e-6);
        assert_eq!(curve.summarize().tone, Tone::Info);
        assert!(curve.summarize().text.contains("follow gamma 2.2"));
        let (name, alternative) = curve.alternative();
        assert_eq!(name, "gamma 2.2");
        for p in &curve.points {
            assert!((alternative(p.asked) - p.measured).abs() < 1e-9);
        }
    }

    #[test]
    fn exact_srgb_is_good() {
        let readings: Vec<Xyz> =
            SDR_CODES.iter().map(|&c| gray(80.0 * TransferFunction::Srgb.decode(f64::from(c) / 255.0))).collect();
        assert_eq!(evaluate(false, &readings).unwrap().summarize().tone, Tone::Good);
    }

    #[test]
    fn hdr_level_and_peak() {
        let readings: Vec<Xyz> = mhc2_hdr::LADDER.iter().map(|n| gray((n * 0.96).min(600.0))).collect();
        let insight = evaluate(true, &readings).unwrap().summarize();
        assert_eq!(insight.tone, Tone::Good);
        assert!(insight.text.contains("96% of the light"), "{}", insight.text);
        assert!(insight.text.contains("up to 600 cd/m²"), "{}", insight.text);
        assert!(evaluate(true, &readings[1..]).is_none());
    }
}
