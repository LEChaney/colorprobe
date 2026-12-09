//! Color space accuracy: how faithfully the whole chain (app → Windows color
//! management → display) reproduces the colors of a standard color space.
//!
//! For each space the patch window shows a set of colors (white, grays,
//! primaries, secondaries and some muted colors). Each measurement is compared
//! with what the color space says it should be:
//!
//! * Both are made relative: the measured white of the run has Y = 1, as the
//!   space's own white does. So overall brightness doesn't count, but the
//!   white point, the tone curve and every color's hue and saturation do.
//! * Both go to CIELAB against D65 (the white of all four spaces), and the
//!   difference is CIEDE2000 (ΔE₀₀). This "absolute" score counts the white
//!   point error in every color.
//! * A second, "white-adapted" score uses the measured white as the Lab
//!   reference for the measurements, the way the eye adapts to a display's
//!   white. It isolates how well colors are reproduced relative to that white.
//!
//! Colors the panel physically can't show (outside its measured native
//! gamut) are listed separately rather than counted as errors.

use crate::color::difference::{Lab, delta_e_2000};
use crate::color::gamut::Triangle;
use crate::color::patch_color::{PatchColor, StandardSpace};
use crate::color::temperature::D65;
use crate::color::xyz::{Xy, Xyz};

use super::reading::{Insight, Tone};

/// A color space to test, and the path its colors take to the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TestSpace {
    /// sRGB as ordinary apps send it: 8-bit values with no color space.
    Srgb8,
    /// A standard space sent as scRGB (how color-managed wide-gamut apps do it).
    Wide(StandardSpace),
}

impl TestSpace {
    pub const ALL: [TestSpace; 4] = [
        TestSpace::Srgb8,
        TestSpace::Wide(StandardSpace::DisplayP3),
        TestSpace::Wide(StandardSpace::AdobeRgb),
        TestSpace::Wide(StandardSpace::Rec2020),
    ];

    pub fn name(self) -> &'static str {
        match self {
            TestSpace::Srgb8 => "sRGB (8-bit, like ordinary apps)",
            TestSpace::Wide(space) => space.name(),
        }
    }

    pub fn short_name(self) -> &'static str {
        match self {
            TestSpace::Srgb8 => "sRGB",
            TestSpace::Wide(space) => space.name(),
        }
    }

    /// The color for encoded values `rgb` (0–1) in this space.
    fn color(self, rgb: [f64; 3]) -> PatchColor {
        match self {
            TestSpace::Srgb8 => PatchColor::Untagged8(rgb.map(|v| (v * 255.0).round() as u8)),
            TestSpace::Wide(space) => PatchColor::Encoded { space, rgb },
        }
    }
}

/// One color of a test.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TestPatch {
    pub name: &'static str,
    pub color: PatchColor,
    pub gray: bool,
}

/// The test colors as encoded values; the first must be white.
const PATCHES: [(&str, [f64; 3]); 15] = [
    ("White", [1.0, 1.0, 1.0]),
    ("Gray 80%", [0.8, 0.8, 0.8]),
    ("Gray 60%", [0.6, 0.6, 0.6]),
    ("Gray 40%", [0.4, 0.4, 0.4]),
    ("Gray 20%", [0.2, 0.2, 0.2]),
    ("Red", [1.0, 0.0, 0.0]),
    ("Green", [0.0, 1.0, 0.0]),
    ("Blue", [0.0, 0.0, 1.0]),
    ("Cyan", [0.0, 1.0, 1.0]),
    ("Magenta", [1.0, 0.0, 1.0]),
    ("Yellow", [1.0, 1.0, 0.0]),
    ("Muted red", [0.75, 0.35, 0.3]),
    ("Muted green", [0.35, 0.7, 0.3]),
    ("Muted blue", [0.3, 0.4, 0.75]),
    ("Skin tone", [0.9, 0.7, 0.58]),
];

/// The patches for one space, white first.
pub fn test_patches(space: TestSpace) -> Vec<TestPatch> {
    PATCHES
        .iter()
        .map(|&(name, rgb)| TestPatch {
            name,
            color: space.color(rgb),
            gray: rgb[0] == rgb[1] && rgb[1] == rgb[2],
        })
        .collect()
}

/// The verdict on one patch.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PatchResult {
    pub patch: TestPatch,
    /// Measured XYZ in cd/m².
    pub measured: Xyz,
    /// Target and measured chromaticity.
    pub target_xy: Option<Xy>,
    pub measured_xy: Option<Xy>,
    /// Target and measured luminance relative to the measured white.
    pub target_y: f64,
    pub measured_y: f64,
    pub delta_e: f64,
    /// ΔE₀₀ with the white point error removed (measured white as reference).
    pub delta_e_adapted: f64,
    /// False if the target lies outside the panel's measured native gamut.
    pub reproducible: bool,
}

/// All results for one space.
#[derive(Debug, Clone, PartialEq)]
pub struct SpaceResult {
    pub space: TestSpace,
    pub patches: Vec<PatchResult>,
}

/// Compare the measurements of one space's patches (in [`test_patches`]
/// order) with their targets. `native` is the panel's native gamut, if known.
pub fn evaluate(space: TestSpace, measured: &[Xyz], native: Option<&Triangle>) -> SpaceResult {
    let patches = test_patches(space);
    let white_y = measured.first().map(|w| w.y).filter(|&y| y > 0.0).unwrap_or(1.0);
    let d65 = D65.to_xyz(1.0);
    let measured_white = measured
        .first()
        .map(|w| w.scaled(1.0 / white_y))
        .filter(|w| w.x > 0.0 && w.z > 0.0)
        .unwrap_or(d65);
    let results = patches
        .iter()
        .zip(measured)
        .map(|(patch, &m)| {
            let target = patch.color.target_xyz();
            let rel = m.scaled(1.0 / white_y);
            let target_lab = Lab::from_xyz(target, d65);
            let delta_e = delta_e_2000(target_lab, Lab::from_xyz(rel, d65));
            let delta_e_adapted = delta_e_2000(target_lab, Lab::from_xyz(rel, measured_white));
            let target_xy = target.xy();
            let reproducible = match (native, target_xy) {
                (Some(tri), Some(xy)) if !patch.gray => tri.contains(xy, 0.002),
                _ => true,
            };
            PatchResult {
                patch: *patch,
                measured: m,
                target_xy,
                measured_xy: m.xy(),
                target_y: target.y,
                measured_y: rel.y,
                delta_e,
                delta_e_adapted,
                reproducible,
            }
        })
        .collect();
    SpaceResult { space, patches: results }
}

/// Average absolute and white-adapted ΔE₀₀ over the reproducible patches.
pub fn averages(result: &SpaceResult) -> (f64, f64) {
    let ok: Vec<&PatchResult> = result.patches.iter().filter(|p| p.reproducible).collect();
    let n = ok.len().max(1) as f64;
    (
        ok.iter().map(|p| p.delta_e).sum::<f64>() / n,
        ok.iter().map(|p| p.delta_e_adapted).sum::<f64>() / n,
    )
}

/// A word for a ΔE₀₀ value.
pub fn grade(delta_e: f64) -> &'static str {
    match delta_e {
        d if d < 1.0 => "invisible",
        d if d < 2.0 => "very good",
        d if d < 3.0 => "good",
        d if d < 5.0 => "visible",
        _ => "large",
    }
}

fn tone_for(delta_e: f64) -> Tone {
    if delta_e < 2.0 {
        Tone::Good
    } else if delta_e < 5.0 {
        Tone::Info
    } else {
        Tone::Warning
    }
}

/// Readable findings for one space.
pub fn summarize(result: &SpaceResult) -> Vec<Insight> {
    let mut out = Vec::new();
    let name = result.space.short_name();
    let ok: Vec<&PatchResult> = result.patches.iter().filter(|p| p.reproducible).collect();
    let out_of_gamut: Vec<&PatchResult> = result.patches.iter().filter(|p| !p.reproducible).collect();
    if ok.is_empty() {
        return out;
    }
    let (mean, mean_adapted) = averages(result);
    let worst = ok.iter().max_by(|a, b| a.delta_e.total_cmp(&b.delta_e)).expect("non-empty");
    let worst_adapted = ok
        .iter()
        .max_by(|a, b| a.delta_e_adapted.total_cmp(&b.delta_e_adapted))
        .expect("non-empty");
    out.push(Insight::new(
        format!("{name}: average ΔE₀₀ {mean:.2} ({})", grade(mean)),
        format!(
            "Over {} colors the panel can show. Worst: {} at ΔE₀₀ {:.2}. With the white point \
             error removed (your eye adapts to the display's white), the average is \
             {mean_adapted:.2} ({}), worst {} at {:.2}. Below 1 is invisible side by side, below \
             2 hard to see, above 3 obvious.",
            ok.len(),
            worst.patch.name,
            worst.delta_e,
            grade(mean_adapted),
            worst_adapted.patch.name,
            worst_adapted.delta_e_adapted,
        ),
        tone_for(mean),
    ));

    if let Some(white) = result.patches.first().and_then(|p| p.measured_xy) {
        let du_v = white.to_uv().distance(D65.to_uv());
        out.push(Insight::new(
            "White",
            format!(
                "White measured at xy ({:.4}, {:.4}), Δu′v′ {du_v:.4} from D65. A white point \
                 error tints every color, so it shows up in every patch's ΔE.",
                white.x, white.y
            ),
            if du_v < 0.004 { Tone::Good } else { Tone::Warning },
        ));
    }

    let grays: Vec<&PatchResult> = result.patches.iter().filter(|p| p.patch.gray && p.target_y < 0.999).collect();
    if !grays.is_empty() {
        let lines: Vec<String> = grays
            .iter()
            .map(|g| {
                format!(
                    "{}: {:.1}% of white (target {:.1}%)",
                    g.patch.name,
                    g.measured_y * 100.0,
                    g.target_y * 100.0
                )
            })
            .collect();
        let darker = grays.iter().filter(|g| g.measured_y < g.target_y * 0.95).count();
        let lighter = grays.iter().filter(|g| g.measured_y > g.target_y * 1.05).count();
        let verdict = if darker > grays.len() / 2 {
            " Grays come out darker than the space's curve: the tone curve is steeper (a higher effective gamma)."
        } else if lighter > grays.len() / 2 {
            " Grays come out lighter than the space's curve: shadows are lifted (a lower effective gamma)."
        } else {
            " The tone curve follows the space's curve closely."
        };
        out.push(Insight::new("Grays", format!("{}.{verdict}", lines.join("; ")), Tone::Info));
    }

    if !out_of_gamut.is_empty() {
        let names: Vec<&str> = out_of_gamut.iter().map(|p| p.patch.name).collect();
        out.push(Insight::new(
            "Beyond this panel",
            format!(
                "{} {} outside the panel's measured native gamut, so no setting can reproduce \
                 {}; left out of the averages. The measurement shows where {} end up (clipped to \
                 the panel's edge).",
                names.join(", "),
                if names.len() == 1 { "lies" } else { "lie" },
                if names.len() == 1 { "it" } else { "them" },
                if names.len() == 1 { "it" } else { "they" },
            ),
            Tone::Info,
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::rgb_space::RgbSpace;

    fn perfect_measurements(space: TestSpace, nits: f64) -> Vec<Xyz> {
        test_patches(space).iter().map(|p| p.color.target_xyz().scaled(nits)).collect()
    }

    #[test]
    fn perfect_display_scores_zero() {
        for space in TestSpace::ALL {
            let r = evaluate(space, &perfect_measurements(space, 160.0), None);
            assert_eq!(r.patches.len(), PATCHES.len());
            for p in &r.patches {
                assert!(p.delta_e < 1e-6, "{} {}: {}", space.name(), p.patch.name, p.delta_e);
            }
        }
    }

    #[test]
    fn rec2020_primaries_beyond_p3_panel_are_excluded() {
        let space = TestSpace::Wide(StandardSpace::Rec2020);
        let p3 = RgbSpace::display_p3();
        let native = Triangle {
            red: p3.red,
            green: p3.green,
            blue: p3.blue,
        };
        let r = evaluate(space, &perfect_measurements(space, 100.0), Some(&native));
        let green = r.patches.iter().find(|p| p.patch.name == "Green").unwrap();
        assert!(!green.reproducible);
        let white = r.patches.iter().find(|p| p.patch.name == "White").unwrap();
        assert!(white.reproducible);
        let text = summarize(&r).iter().map(|i| i.heading.clone()).collect::<Vec<_>>().join("|");
        assert!(text.contains("Beyond this panel"), "{text}");
    }

    #[test]
    fn oversaturated_srgb_red_is_penalized() {
        let space = TestSpace::Srgb8;
        let mut m = perfect_measurements(space, 100.0);
        // Red index 5: show P3 red instead of sRGB red, same luminance.
        let y = m[5].y;
        m[5] = RgbSpace::display_p3().red.to_xyz(y);
        let r = evaluate(space, &m, None);
        assert!(r.patches[5].delta_e > 3.0, "{}", r.patches[5].delta_e);
    }
}
