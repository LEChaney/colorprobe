//! Guidance for adjusting a monitor's white with its own red, green and blue
//! sliders, before a calibration profile takes care of the rest.
//!
//! White is a mix of the panel's three primaries. From their measured colors
//! it is possible to solve how much of each the current white contains and
//! how much the target white needs. The channel with the least light to spare
//! is the limit: a slider at its maximum can't add light, so balancing means
//! turning the *other* two down to match it.

use super::matrix::Mat3;
use super::xyz::{Xy, Xyz};

/// White this close to the target (Δu′v′) is not worth adjusting further.
pub const CLOSE_ENOUGH: f64 = 0.0015;
/// A channel within this fraction of the others needs no change.
const CHANNEL_TOLERANCE: f64 = 0.01;
/// Beyond this excess, suggest a bigger move.
const LARGE_EXCESS: f64 = 0.06;

/// How one reading of white compares with the target.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WhiteBalance {
    /// The measured white.
    pub white: Xyz,
    /// Distance from the target white in u′v′.
    pub delta_uv: f64,
    /// How much too strong red, green and blue are, relative to the weakest
    /// channel: 0 for that one, 0.05 for a channel with 5% too much light.
    pub excess: [f64; 3],
}

impl WhiteBalance {
    /// Compare `white` with `target`, given the panel's primaries (measured
    /// at full signal; their brightness doesn't matter, so sliders may have
    /// moved since). `None` if the readings make no sense.
    pub fn new(primaries: &[Xyz; 3], white: Xyz, target: Xy) -> Option<WhiteBalance> {
        let [r, g, b] = primaries.map(Xyz::to_array);
        let light_to_rgb = Mat3::from_columns(r, g, b).inverse()?;
        let has = light_to_rgb.apply(white.to_array());
        let needs = light_to_rgb.apply(target.to_xyz(white.y).to_array());
        let strength: [f64; 3] = std::array::from_fn(|c| has[c] / needs[c]);
        let weakest = strength.iter().copied().fold(f64::INFINITY, f64::min);
        if !strength.iter().all(|s| s.is_finite() && *s > 0.0) {
            return None;
        }
        Some(WhiteBalance {
            white,
            delta_uv: white.uv()?.distance(target.to_uv()),
            excess: strength.map(|s| s / weakest - 1.0),
        })
    }

    pub fn close_enough(&self) -> bool {
        self.delta_uv < CLOSE_ENOUGH
    }

    /// What to do with each slider.
    pub fn advice(&self) -> [Advice; 3] {
        self.excess.map(|e| match e {
            _ if self.close_enough() => Advice::Keep,
            e if e < CHANNEL_TOLERANCE => Advice::Keep,
            e if e < LARGE_EXCESS => Advice::LowerSlightly,
            _ => Advice::Lower,
        })
    }

    /// One line, such as "lower blue slightly (3% too strong)".
    pub fn summary(&self) -> String {
        if self.close_enough() {
            return "white is on target".into();
        }
        let moves: Vec<String> = ["red", "green", "blue"]
            .iter()
            .zip(self.advice())
            .zip(self.excess)
            .filter_map(|((name, advice), excess)| {
                let percent = excess * 100.0;
                match advice {
                    Advice::Keep => None,
                    Advice::LowerSlightly => Some(format!("lower {name} slightly ({percent:.0}% too strong)")),
                    Advice::Lower => Some(format!("lower {name} ({percent:.0}% too strong)")),
                }
            })
            .collect();
        if moves.is_empty() { "almost there: only tiny changes left".into() } else { moves.join(", ") }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Advice {
    Keep,
    LowerSlightly,
    Lower,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::rgb_space::RgbSpace;
    use crate::color::temperature::D65;

    /// White and primaries of a P3 panel with per-channel slider settings.
    fn panel(sliders: [f64; 3]) -> ([Xyz; 3], Xyz) {
        let m = RgbSpace::display_p3().rgb_to_xyz();
        let primaries = std::array::from_fn(|c| Xyz::from_array([m.0[0][c], m.0[1][c], m.0[2][c]]).scaled(100.0));
        (primaries, Xyz::from_array(m.apply(sliders)).scaled(100.0))
    }

    #[test]
    fn balanced_white_needs_nothing() {
        let (p, white) = panel([0.8; 3]);
        let b = WhiteBalance::new(&p, white, D65).unwrap();
        assert!(b.close_enough() && b.advice() == [Advice::Keep; 3], "{b:?}");
    }

    #[test]
    fn finds_the_channels_that_are_too_strong() {
        let (p, white) = panel([0.8, 0.84, 1.0]);
        let b = WhiteBalance::new(&p, white, D65).unwrap();
        assert!((b.excess[0]).abs() < 1e-9 && (b.excess[1] - 0.05).abs() < 1e-3 && (b.excess[2] - 0.25).abs() < 1e-3, "{b:?}");
        assert_eq!(b.advice(), [Advice::Keep, Advice::LowerSlightly, Advice::Lower]);
        assert_eq!(b.summary(), "lower green slightly (5% too strong), lower blue (25% too strong)");
    }

    #[test]
    fn nonsense_readings_give_no_advice() {
        let (p, _) = panel([1.0; 3]);
        assert!(WhiteBalance::new(&p, Xyz::new(0.0, 0.0, 0.0), D65).is_none());
    }
}
