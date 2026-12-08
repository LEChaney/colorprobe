//! Summarizing a "display check": measurements of white, black and the three
//! primaries of one display.

use crate::color::gamut::{self, Triangle};
use crate::color::rgb_space::RgbSpace;
use crate::color::temperature::D65;
use crate::color::xyz::Xyz;

use super::reading::{Context, Insight, Tone, describe_luminance};

/// Raw results of a display check.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DisplayCheck {
    pub white: Xyz,
    pub black: Xyz,
    pub red: Xyz,
    pub green: Xyz,
    pub blue: Xyz,
}

impl DisplayCheck {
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
    }
}
