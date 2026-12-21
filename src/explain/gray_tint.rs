//! Gray tint: whether grays are neutral, or lean towards a color.
//!
//! A tone curve only says how much light each gray gives. Its color can be
//! off too, and differently at each level: white may be perfect while the
//! grays below it look yellow. Two numbers describe that:
//!
//! * **RGB balance**: how much red, green and blue light a gray contains,
//!   where 100% each is a neutral D65 gray of that brightness.
//! * **Δu′v′**: how far its color is from D65, in steps the eye sees as
//!   about equal. Below 0.002 is hard to see even side by side.

use crate::color::rgb_space::RgbSpace;
use crate::color::temperature::D65;
use crate::color::xyz::Xyz;

use super::accuracy::SpaceResult;
use super::reading::{Insight, Tone};
use super::tone_curve::{Kind, ToneCurve};

/// Tints up to this Δu′v′ are hard to see.
pub const HARD_TO_SEE: f64 = 0.002;
/// Tints from this Δu′v′ on are easy to see.
pub const EASY_TO_SEE: f64 = 0.004;
/// Grays dimmer than this share of white are left out of the verdict: the
/// screen's own black tints them, and the instrument is less exact there.
const DARKEST: f64 = 0.02;

#[derive(Debug, Clone, PartialEq)]
pub struct TintPoint {
    /// Signal (0–1), or cd/m² in HDR.
    pub asked: f64,
    /// Red, green and blue light, where 1 each is neutral.
    pub balance: [f64; 3],
    /// Δu′v′ from D65.
    pub from_d65: f64,
    /// Δu′v′ from the display's own white.
    pub from_white: f64,
    /// Bright enough to judge.
    pub counts: bool,
}

impl TintPoint {
    fn new(asked: f64, xyz: Xyz, white: Xyz) -> Option<TintPoint> {
        let uv = xyz.uv()?;
        Some(TintPoint {
            asked,
            balance: RgbSpace::srgb().xyz_to_rgb().apply(xyz.scaled(1.0 / xyz.y).to_array()),
            from_d65: uv.distance(D65.to_uv()),
            from_white: uv.distance(white.uv()?),
            counts: xyz.y >= DARKEST * white.y,
        })
    }

    /// What the gray looks like next to a neutral one.
    pub fn name(&self) -> &'static str {
        if self.from_d65 <= HARD_TO_SEE { "neutral" } else { hue(self.balance) }
    }
}

/// The color a gray leans to: that of the channel furthest from the other
/// two, or its opposite if there is too little of it.
fn hue(balance: [f64; 3]) -> &'static str {
    let off = |c: usize| balance[c] - (balance[(c + 1) % 3] + balance[(c + 2) % 3]) / 2.0;
    let c = (0..3).max_by(|&a, &b| off(a).abs().total_cmp(&off(b).abs())).unwrap_or(0);
    match (c, off(c) > 0.0) {
        (0, true) => "red",
        (0, false) => "cyan",
        (1, true) => "green",
        (1, false) => "magenta",
        (_, true) => "blue",
        (_, false) => "yellow",
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct GrayTint {
    pub kind: Kind,
    /// From dark to bright. Readings without any light are left out.
    pub points: Vec<TintPoint>,
    white: TintPoint,
}

impl GrayTint {
    pub fn new(curve: &ToneCurve) -> Option<GrayTint> {
        // In HDR the brightest patches are often beyond the panel, so a
        // usual level for white stands in for it there.
        let white = match curve.kind {
            Kind::Sdr(_) => curve.points.last(),
            Kind::Hdr => curve.points.iter().min_by(|a, b| (a.asked - 100.0).abs().total_cmp(&(b.asked - 100.0).abs())),
        }?;
        let points = curve.points.iter().filter_map(|p| TintPoint::new(p.asked, p.xyz, white.xyz)).collect();
        Some(GrayTint { kind: curve.kind, points, white: TintPoint::new(white.asked, white.xyz, white.xyz)? })
    }

    /// The gray patches of an accuracy test in any space.
    pub fn from_test(result: &SpaceResult) -> Option<GrayTint> {
        GrayTint::new(&ToneCurve::from_test_grays(result)?)
    }

    fn worst(&self, off: impl Fn(&TintPoint) -> f64) -> &TintPoint {
        self.points.iter().filter(|p| p.counts).max_by(|a, b| off(a).total_cmp(&off(b))).unwrap_or(&self.white)
    }

    /// The gray furthest from neutral.
    pub fn most_tinted(&self) -> &TintPoint {
        self.worst(|p| p.from_d65)
    }

    pub fn is_hdr(&self) -> bool {
        self.kind == Kind::Hdr
    }

    /// "60%" or "100 cd/m²".
    pub fn level(&self, p: &TintPoint) -> String {
        if self.is_hdr() { format!("{} cd/m²", p.asked) } else { format!("{:.0}%", p.asked * 100.0) }
    }

    /// Are the grays neutral, in words.
    pub fn summarize(&self) -> Insight {
        let worst = self.most_tinted();
        let own = self.worst(|p| p.from_white);
        if worst.from_d65 <= HARD_TO_SEE {
            let text = format!(
                "Neutral: every gray is within Δu′v′ {:.4} of D65, which is hard to see even side by side.",
                worst.from_d65
            );
            return Insight::new("Gray tint", text, Tone::Good);
        }
        let strength = if worst.from_d65 < EASY_TO_SEE { "slightly " } else { "" };
        let mut text = format!(
            "The most tinted gray is the one at {}: {strength}{}, Δu′v′ {:.4} from D65. Up to {HARD_TO_SEE} is hard to \
             see, and from {EASY_TO_SEE} it is easy to see. White itself is {} ({:.4}).",
            self.level(worst),
            worst.name(),
            worst.from_d65,
            self.white.name(),
            self.white.from_d65
        );
        text += &if own.from_white <= HARD_TO_SEE {
            " The grays match this display's own white, so the tint comes from its white point. Your eye mostly adapts \
             to that."
                .to_owned()
        } else {
            format!(
                " The gray at {} differs most from this display's own white (Δu′v′ {:.4}). Your eye can't adapt to \
                 that, because it sees white and grays together.",
                self.level(own),
                own.from_white
            )
        };
        Insight::new("Gray tint", text, if worst.from_d65 < EASY_TO_SEE { Tone::Info } else { Tone::Warning })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::rgb_space::TransferFunction;

    /// Grays at these signals, with this much red, green and blue light.
    fn tint(grays: &[(f64, [f64; 3])]) -> GrayTint {
        let grays: Vec<(f64, Xyz)> = grays
            .iter()
            .map(|&(v, rgb)| {
                let light = TransferFunction::Srgb.decode(v) * 100.0;
                (v, Xyz::from_array(RgbSpace::srgb().rgb_to_xyz().apply(rgb.map(|c| c * light))))
            })
            .collect();
        GrayTint::new(&ToneCurve::sdr(TransferFunction::Srgb, &grays).unwrap()).unwrap()
    }

    #[test]
    fn names_the_tint() {
        let names = [
            ([1.0, 1.0, 0.9], "yellow"),
            ([1.0, 1.0, 1.1], "blue"),
            ([1.05, 1.0, 1.0], "red"),
            ([0.95, 1.0, 1.0], "cyan"),
            ([1.0, 1.05, 1.0], "green"),
            ([1.0, 0.95, 1.0], "magenta"),
            ([1.0; 3], "neutral"),
        ];
        for (rgb, name) in names {
            assert_eq!(tint(&[(1.0, rgb)]).most_tinted().name(), name);
        }
    }

    #[test]
    fn neutral_grays_are_good() {
        let t = tint(&[(0.2, [1.0; 3]), (0.6, [1.0; 3]), (1.0, [1.0; 3])]);
        assert_eq!(t.summarize().tone, Tone::Good);
        assert!(t.points.iter().all(|p| p.balance.iter().all(|b| (b - 1.0).abs() < 1e-3)));
    }

    #[test]
    fn tells_tinted_grays_from_a_tinted_white() {
        let yellow = [1.0, 1.0, 0.85];
        let grays_only = tint(&[(0.2, [1.0; 3]), (0.6, yellow), (1.0, [1.0; 3])]).summarize();
        assert_eq!(grays_only.tone, Tone::Warning);
        assert!(grays_only.text.contains("at 60%: yellow"), "{}", grays_only.text);
        assert!(grays_only.text.contains("White itself is neutral") && grays_only.text.contains("can't adapt"));
        let everything = tint(&[(0.2, yellow), (0.6, yellow), (1.0, yellow)]).summarize();
        assert!(everything.text.contains("comes from its white point"), "{}", everything.text);
    }

    #[test]
    fn near_black_does_not_decide() {
        let t = tint(&[(0.05, [1.0, 1.0, 2.0]), (0.6, [1.0; 3]), (1.0, [1.0; 3])]);
        assert!(!t.points[0].counts);
        assert_eq!(t.summarize().tone, Tone::Good);
    }
}
