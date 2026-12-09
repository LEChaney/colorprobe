//! Summarizing a "display check": measurements of white, black and the three
//! primaries of one display.

use crate::color::gamut::{self, Triangle};
use crate::color::rgb_space::RgbSpace;
use crate::color::temperature::D65;
use crate::color::patch_color::PatchColor;
use crate::color::xyz::Xyz;
use crate::platform::ColorMode;

use super::reading::{Context, Insight, Tone, describe_luminance};

/// Raw results of a display check.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DisplayCheck {
    pub white: Xyz,
    pub black: Xyz,
    pub red: Xyz,
    pub green: Xyz,
    pub blue: Xyz,
    /// How far (Δu′v′) red, green and blue moved when the check asked again
    /// for a color twice as far outside the panel's gamut. Small = the
    /// readings are the panel's true corners.
    pub primary_drift: Option<[f64; 3]>,
    /// How the OS treated the display during the check, if known.
    pub mode: Option<ColorMode>,
}

/// Below this drift (Δu′v′) a primary counts as the panel's true corner.
/// About the repeatability of the instrument on a saturated primary.
pub const CORNER_TOLERANCE: f64 = 0.002;

/// The patches of a display check, in order.
///
/// They go out as scRGB so they get past Windows color management. Each
/// primary asks for a color far outside every real panel (one channel high,
/// the other two strongly negative). Windows converts it to the panel's own
/// RGB and clamps each channel to 0–1, which leaves exactly full red (or green,
/// or blue) of the panel. With no color management the same values clamp to
/// plain full red, green and blue. Either way the check measures the panel's
/// native primaries.
///
/// The last three steps ask again, twice as far out. If the panel's corner
/// was reached, the two readings agree; that is the check that the clamp
/// really landed on the corner.
pub const NATIVE_STEPS: [(&str, PatchColor); 8] = [
    ("White", PatchColor::ScRgb([1.0, 1.0, 1.0])),
    ("Black", PatchColor::ScRgb([0.0, 0.0, 0.0])),
    ("Red", PatchColor::ScRgb([4.0, -2.0, -2.0])),
    ("Green", PatchColor::ScRgb([-2.0, 4.0, -2.0])),
    ("Blue", PatchColor::ScRgb([-2.0, -2.0, 4.0])),
    ("Red, further out", PatchColor::ScRgb([8.0, -4.0, -4.0])),
    ("Green, further out", PatchColor::ScRgb([-4.0, 8.0, -4.0])),
    ("Blue, further out", PatchColor::ScRgb([-4.0, -4.0, 8.0])),
];

impl DisplayCheck {
    /// Assemble a check from measurements of [`NATIVE_STEPS`], in order.
    /// The primaries use the further-out readings; the nearer ones only
    /// serve to confirm that the panel's corner was reached.
    pub fn from_native_results(r: &[Xyz], mode: Option<ColorMode>) -> DisplayCheck {
        assert_eq!(r.len(), NATIVE_STEPS.len(), "one measurement per native step");
        let drift = |a: Xyz, b: Xyz| Some(a.xy()?.to_uv().distance(b.xy()?.to_uv()));
        let primary_drift = match (drift(r[2], r[5]), drift(r[3], r[6]), drift(r[4], r[7])) {
            (Some(dr), Some(dg), Some(db)) => Some([dr, dg, db]),
            _ => None,
        };
        DisplayCheck {
            white: r[0],
            black: r[1],
            red: r[5],
            green: r[6],
            blue: r[7],
            primary_drift,
            mode,
        }
    }

    /// The display's native gamut triangle, if all primaries gave light.
    pub fn triangle(&self) -> Option<Triangle> {
        Some(Triangle {
            red: self.red.xy()?,
            green: self.green.xy()?,
            blue: self.blue.xy()?,
        })
    }
}

/// Turn a display check into readable findings.
pub fn summarize(ctx: &Context, check: &DisplayCheck) -> Vec<Insight> {
    let mut out = Vec::new();

    if check.white.y < 2.0 || (check.black.y > 1e-4 && check.white.y < 5.0 * check.black.y) {
        out.push(Insight::new(
            "The screen may have been off",
            "White was hardly brighter than black, so the instrument was probably not seeing              the patches: the display may have gone to sleep, or the sensor is not on the patch              window. The numbers below are not meaningful; run the check again.",
            Tone::Warning,
        ));
    }
    out.push(Insight::new("Peak white", describe_luminance(check.white.y), Tone::Info));

    let contrast = if check.black.y > 1e-4 {
        format!(
            "Black measured {:.3} cd/m², so the contrast ratio is about {:.0}:1. Typical: IPS ≈ 1000:1, VA ≈ 3000:1, OLED effectively infinite.",
            check.black.y,
            check.white.y / check.black.y
        )
    } else {
        "Black is below what the instrument can detect: effectively infinite contrast (OLED, or local dimming switching zones off).".to_owned()
    };
    out.push(Insight::new("Contrast", contrast, Tone::Info));

    // Additivity: R + G + B should equal W on a well-behaved display.
    let sum_y = check.red.y + check.green.y + check.blue.y;
    if check.white.y > 0.0 {
        let ratio = sum_y / check.white.y;
        let tone = if (0.95..1.05).contains(&ratio) { Tone::Good } else { Tone::Warning };
        out.push(Insight::new(
            "Additivity",
            format!(
                "Red + green + blue luminance adds up to {:.0}% of white. 100% means the \
                 primaries mix linearly; big deviations come from things like a white subpixel \
                 (WOLED), brightness limiting, or dynamic contrast.",
                ratio * 100.0
            ),
            tone,
        ));
    }

    if let Some(w) = check.white.xy() {
        let du_v = w.to_uv().distance(D65.to_uv());
        out.push(Insight::new(
            "White point",
            format!(
                "White is at xy ({:.4}, {:.4}), Δu′v′ {du_v:.4} from D65.",
                w.x, w.y
            ),
            if du_v < 0.004 { Tone::Good } else { Tone::Warning },
        ));
        out.extend(super::reading::explain(ctx, check.white, None, None, None).into_iter().filter(|i| i.heading == "Color temperature"));
    }

    if let Some(drift) = check.primary_drift {
        let moved: Vec<String> = ["red", "green", "blue"]
            .iter()
            .zip(drift)
            .filter(|(_, d)| *d > CORNER_TOLERANCE)
            .map(|(name, d)| format!("{name} moved by Δu′v′ {d:.4}"))
            .collect();
        let worst = drift.iter().copied().fold(0.0, f64::max);
        let (text, tone) = if moved.is_empty() {
            (
                format!(
                    "Each primary was measured twice, the second time asking for a color twice as \
                     far outside the panel's gamut. The readings agree (largest change Δu′v′ \
                     {worst:.4}), so the panel was driven to its full red, green and blue: these \
                     are its native primaries, not an approximation."
                ),
                Tone::Good,
            )
        } else {
            (
                format!(
                    "Asking for a color further outside the gamut changed the result: {}. That \
                     primary may not have reached the panel's corner (for example if the OS \
                     compresses out-of-gamut colors instead of clipping them). The diagram uses \
                     the further-out reading.",
                    moved.join(", ")
                ),
                Tone::Warning,
            )
        };
        out.push(Insight::new("Native primaries", text, tone));
    }

    match check.mode {
        Some(ColorMode::AutoColorManaged) => out.push(Insight::new(
            "Auto color management was on",
            "The primaries above are still the panel's own (they were pushed past its gamut \
             edge), but white and black went through Windows' conversion. To see the panel's \
             untouched white, tick \"Switch ACM off during the check\".",
            Tone::Info,
        )),
        Some(ColorMode::Hdr) => out.push(Insight::new(
            "HDR was on",
            "White is the SDR white level Windows chose (the \"SDR content brightness\" \
             slider), not the panel's peak.",
            Tone::Info,
        )),
        Some(ColorMode::Sdr) | None => {}
    }

    if let Some(native) = check.triangle() {
        let lines: Vec<String> = RgbSpace::references()
            .iter()
            .map(|space| {
                let reference = Triangle {
                    red: space.red,
                    green: space.green,
                    blue: space.blue,
                };
                format!(
                    "{}: {:.0}% covered (xy), {:.0}% (u′v′); display area is {:.0}% of it",
                    space.name,
                    gamut::coverage(&native, &reference) * 100.0,
                    gamut::coverage_uv(&native, &reference) * 100.0,
                    native.area() / reference.area() * 100.0
                )
            })
            .collect();
        out.push(Insight::new(
            "Gamut coverage",
            format!(
                "{}.\n\nIf sRGB coverage is ~100% and the display area is far larger than \
                 sRGB, the panel is wide gamut: sRGB content will look oversaturated on it \
                 unless something (the app, or Windows ACM / HDR) color manages it. If the \
                 triangle matches sRGB almost exactly, the panel itself (or a monitor sRGB \
                 mode) is limited to sRGB.",
                lines.join(".\n")
            ),
            Tone::Info,
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn srgb_display() -> DisplayCheck {
        let s = RgbSpace::srgb();
        let m = s.rgb_to_xyz();
        let col = |rgb: [f64; 3]| Xyz::from_array(m.apply(rgb)).scaled(200.0);
        DisplayCheck {
            white: col([1.0, 1.0, 1.0]),
            black: col([0.001, 0.001, 0.001]),
            red: col([1.0, 0.0, 0.0]),
            green: col([0.0, 1.0, 0.0]),
            blue: col([0.0, 0.0, 1.0]),
            primary_drift: Some([0.0005, 0.001, 0.0008]),
            mode: Some(ColorMode::Sdr),
        }
    }

    #[test]
    fn ideal_srgb_display() {
        let ctx = Context::new();
        let out = summarize(&ctx, &srgb_display());
        let get = |h: &str| out.iter().find(|i| i.heading == h).unwrap();
        assert_eq!(get("Additivity").tone, Tone::Good);
        assert_eq!(get("White point").tone, Tone::Good);
        assert!(get("Contrast").text.contains("1000:1"));
        let coverage = &get("Gamut coverage").text;
        assert!(coverage.contains("sRGB: 100% covered"), "{coverage}");
        assert_eq!(get("Native primaries").tone, Tone::Good);
    }

    #[test]
    fn drifting_primary_is_flagged() {
        let ctx = Context::new();
        let mut check = srgb_display();
        check.primary_drift = Some([0.0005, 0.006, 0.0008]);
        let out = summarize(&ctx, &check);
        let native = out.iter().find(|i| i.heading == "Native primaries").unwrap();
        assert_eq!(native.tone, Tone::Warning);
        assert!(native.text.contains("green moved"), "{}", native.text);
    }
}
