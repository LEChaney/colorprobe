//! Interpreting one measurement in plain language.
//!
//! The functions here take numbers and return short, readable statements.
//! They make no decisions about layout; the GUI and the CLI both print the
//! same [`Insight`]s.

use crate::color::locus::{self, LocusPoint};
use crate::color::observer::Observer;
use crate::color::patch_color::PatchColor;
use crate::color::rgb_space::RgbSpace;
use crate::color::temperature::{self, D65};
use crate::color::xyz::{Xy, Xyz};
use crate::platform::ColorMode;

/// One finding about a measurement.
#[derive(Debug, Clone, PartialEq)]
pub struct Insight {
    pub heading: String,
    pub text: String,
    pub tone: Tone,
}

/// How to present an insight.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Info,
    Good,
    Warning,
}

impl Insight {
    pub(crate) fn new(heading: impl Into<String>, text: impl Into<String>, tone: Tone) -> Insight {
        Insight {
            heading: heading.into(),
            text: text.into(),
            tone,
        }
    }
}

/// Precomputed data the explanations need. Build once and reuse.
pub struct Context {
    pub observer: Observer,
    pub locus: Vec<LocusPoint>,
}

impl Context {
    pub fn new() -> Context {
        let observer = Observer::cie1931();
        let locus = locus::spectral_locus(&observer);
        Context { observer, locus }
    }
}

impl Default for Context {
    fn default() -> Self {
        Self::new()
    }
}

/// Describe a luminance value with everyday reference points.
pub fn describe_luminance(nits: f64) -> String {
    let context = match nits {
        n if n < 0.05 => "essentially black; OLEDs reach 0, good LCDs about 0.05–0.1",
        n if n < 0.5 => "the level of an LCD's black, or a very dark gray",
        n if n < 20.0 => "a dark gray",
        n if n < 80.0 => "a mid-level gray or a dim white",
        n if n < 160.0 => "typical SDR white for a dim room (sRGB's reference is 80 nits)",
        n if n < 350.0 => "typical SDR white for an office or bright room",
        n if n < 700.0 => "bright: HDR highlights or a laptop at full brightness",
        _ => "very bright: HDR peak highlights",
    };
    format!("{nits:.2} cd/m² (nits) — {context}.")
}

/// Who converts colors for the display, if anyone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorHandling {
    /// Nobody: values drive the panel directly.
    Unmanaged,
    /// Windows does (Auto Color Management or HDR).
    Windows,
    /// The app showing the color does, with the display's profile.
    App,
}

impl From<ColorMode> for ColorHandling {
    fn from(mode: ColorMode) -> ColorHandling {
        if mode.manages_untagged() { ColorHandling::Windows } else { ColorHandling::Unmanaged }
    }
}

/// Explain a single measurement.
///
/// * `requested` — what the display was asked to show, if known.
/// * `white` — a previously measured display white, used for relative
///   brightness (e.g. to check the gamma of a gray).
/// * `handling` — who converts colors for this display, if known.
pub fn explain(
    ctx: &Context,
    xyz: Xyz,
    requested: Option<PatchColor>,
    white: Option<Xyz>,
    handling: Option<ColorHandling>,
) -> Vec<Insight> {
    let mut out = Vec::new();
    out.push(Insight::new("Brightness", describe_luminance(xyz.y), Tone::Info));

    let Some(xy) = xyz.xy() else {
        out.push(Insight::new(
            "Color",
            "Too little light to determine a color. Is the sensor on the screen, with the \
             diffuser arm swung away?",
            Tone::Warning,
        ));
        return out;
    };
    if xyz.y < 0.2 {
        out.push(Insight::new(
            "Low light",
            "At this level the sensor sees very few photons, so the color coordinates are \
             noisy. Trust the luminance more than the xy.",
            Tone::Warning,
        ));
    }

    out.push(Insight::new(
        "Chromaticity",
        format!(
            "xy = ({:.4}, {:.4}). This is the color with brightness removed: where the point \
             sits on the horseshoe diagram.",
            xy.x, xy.y
        ),
        Tone::Info,
    ));

    out.extend(describe_hue(ctx, xy));
    out.push(describe_gamut_membership(xy));

    if let Some(req) = requested {
        out.extend(compare_with_request(xyz, xy, req, white, handling));
    }
    out
}

/// White-ish colors get CCT/Duv; colored ones get dominant wavelength.
fn describe_hue(ctx: &Context, xy: Xy) -> Vec<Insight> {
    let mut out = Vec::new();
    let distance_from_d65 = xy.to_uv().distance(D65.to_uv());

    if let Some(cct) = temperature::cct(&ctx.observer, xy).filter(|c| c.duv.abs() < 0.02) {
        let warmth = match cct.kelvin {
            k if k < 3500.0 => "warm (yellowish, like incandescent light)",
            k if k < 5500.0 => "neutral-warm",
            k if k < 7000.0 => "neutral daylight",
            k if k < 9000.0 => "cool (bluish)",
            _ => "very cool (distinctly blue)",
        };
        let tint = match cct.duv {
            d if d > 0.006 => "a noticeably green tint",
            d if d > 0.002 => "a slight green tint (D65 itself is +0.003)",
            d if d < -0.006 => "a noticeably magenta/pink tint",
            d if d < -0.002 => "a slight pink tint",
            _ => "no real tint (right on the black body curve)",
        };
        out.push(Insight::new(
            "Color temperature",
            format!(
                "≈{:.0} K, {warmth}, with Duv {:+.4}: {tint}.",
                cct.kelvin, cct.duv
            ),
            Tone::Info,
        ));
        let tone = if distance_from_d65 < 0.004 { Tone::Good } else { Tone::Info };
        out.push(Insight::new(
            "Compared to D65",
            format!(
                "Δu′v′ = {distance_from_d65:.4} from D65 (sRGB's white). Below ~0.004 the \
                 difference is hard to see side by side."
            ),
            tone,
        ));
    } else if let Some(dw) = locus::dominant_wavelength(&ctx.locus, D65, xy) {
        let text = if dw.complementary {
            format!(
                "A purple/magenta: no single wavelength looks like this. Its complementary \
                 wavelength is {:.0} nm, and its purity is {:.0}%.",
                dw.nm,
                dw.purity * 100.0
            )
        } else {
            format!(
                "Looks like {:.0} nm light mixed with white; purity {:.0}% (100% would be a \
                 pure laser-like wavelength on the edge of the horseshoe).",
                dw.nm,
                dw.purity * 100.0
            )
        };
        out.push(Insight::new("Dominant wavelength", text, Tone::Info));
    }
    out
}

/// Which reference color spaces contain this chromaticity.
fn describe_gamut_membership(xy: Xy) -> Insight {
    let spaces = RgbSpace::references();
    let inside: Vec<&str> = spaces.iter().filter(|s| s.contains(xy)).map(|s| s.name).collect();
    let text = match inside.as_slice() {
        [] => "Outside sRGB, Display P3, Adobe RGB and even Rec.2020.".to_owned(),
        all if all.len() == spaces.len() => "Inside sRGB (and so inside every larger space too).".to_owned(),
        some => format!(
            "Outside sRGB; inside {}. Content limited to sRGB can't produce this color.",
            some.join(", ")
        ),
    };
    Insight::new("Gamut", text, Tone::Info)
}

/// Readings closer than this to a color (Δu′v′) count as matching it.
const MATCH_DISTANCE: f64 = 0.006;

/// Compare the measurement with what was requested.
fn compare_with_request(xyz: Xyz, xy: Xy, req: PatchColor, white: Option<Xyz>, handling: Option<ColorHandling>) -> Vec<Insight> {
    let mut out = Vec::new();
    let space = req.space_name();

    if req.is_gray() {
        // For grays, compare brightness against the request's tone curve.
        if let Some(white) = white.filter(|w| w.y > 0.0) {
            let rel = xyz.y / white.y;
            let expected = req.target_xyz().y;
            let mut text = format!(
                "{:.1}% of white's luminance; {space} expects {:.1}%.",
                rel * 100.0,
                expected * 100.0
            );
            if let Some(level) = req.encoded_gray_level().filter(|l| (0.02..0.98).contains(l))
                && rel > 0.0
            {
                let measured = rel.ln() / level.ln();
                let intended = expected.ln() / level.ln();
                text.push_str(&format!(
                    " That is an effective gamma of {measured:.2} at this level ({space} intends {intended:.2} here)."
                ));
            }
            out.push(Insight::new("Tone curve", text, Tone::Info));
        }
        return out;
    }

    let Some(target) = req.target_xy() else {
        return out;
    };
    let du_v = xy.to_uv().distance(target.to_uv());

    // Saturation: distance from white in u′v′, measured vs the target.
    let w = D65.to_uv();
    let (m, t) = (xy.to_uv(), target.to_uv());
    let sat_ratio = m.distance(w) / t.distance(w).max(1e-9);
    // Hue: angle around the white point.
    let angle = |p: crate::color::xyz::Uv| (p.v - w.v).atan2(p.u - w.u).to_degrees();
    let mut hue_shift = angle(m) - angle(t);
    if hue_shift > 180.0 {
        hue_shift -= 360.0;
    }
    if hue_shift < -180.0 {
        hue_shift += 360.0;
    }

    let matches = |target: Xy| xy.to_uv().distance(target.to_uv()) < MATCH_DISTANCE;
    let cut_to_srgb = !matches(target) && req.clipped_to_srgb_xy().is_some_and(matches);
    let (verdict, tone) = if cut_to_srgb {
        (
            "This matches the color cut down to sRGB. Something limited it to sRGB on the way: \
             the app, Windows, or a panel that is no wider than sRGB.",
            Tone::Warning,
        )
    } else {
        verdict(req, handling, du_v, sat_ratio)
    };
    out.push(Insight::new(
        "Versus requested color",
        format!(
            "As {space}, {} should be at xy ({:.4}, {:.4}). Measured Δu′v′ = {du_v:.4}, \
             saturation {:.0}% of the target, hue rotated by {hue_shift:+.1}°. {verdict}",
            req.label(),
            target.x,
            target.y,
            sat_ratio * 100.0,
        ),
        tone,
    ));
    out
}

/// The plain-language conclusion of a color comparison. Depends on which
/// path the color took and on who converts colors on that path.
fn verdict(req: PatchColor, handling: Option<ColorHandling>, du_v: f64, sat_ratio: f64) -> (&'static str, Tone) {
    if handling == Some(ColorHandling::App) {
        return verdict_on_profile(du_v, sat_ratio);
    }
    let untagged = req.is_untagged();
    let managed = handling.map(|h| h == ColorHandling::Windows);
    if du_v < MATCH_DISTANCE {
        let text = match (untagged, managed) {
            (true, Some(true)) => {
                "Matches sRGB. Windows color management read the 8-bit value as sRGB and \
                 converted it for this panel, so even a wide-gamut panel measures as sRGB here. \
                 Use a Display P3 or Rec.2020 color (scRGB path) to see the panel's full gamut."
            }
            (true, Some(false)) => {
                "Matches sRGB closely, with no OS color management on this display: the \
                 panel's own primary is close to sRGB's."
            }
            (true, None) => {
                "Matches sRGB closely: either the panel's primaries are close to sRGB, or \
                 something (the OS or the app) is color managing."
            }
            (false, _) => "Matches the requested color: the display can show it, and the path is color managed.",
        };
        return (text, Tone::Good);
    }
    if sat_ratio > 1.08 {
        let text = match (untagged, managed) {
            (true, Some(true)) => {
                "More saturated than sRGB intends, although Windows color management is on. The \
                 display's color profile may not describe the panel accurately."
            }
            (true, _) => {
                "More saturated than sRGB intends. Typical of a wide-gamut panel showing 8-bit \
                 values without color management: the value drives the panel's own, wider primary."
            }
            (false, Some(false)) => {
                "More saturated than requested. Windows doesn't manage colors on this display, \
                 so the values probably drove the panel's own, wider primaries directly."
            }
            (false, _) => {
                "More saturated than requested. The OS conversion or the display's profile may \
                 not match the panel."
            }
        };
        return (text, Tone::Warning);
    }
    if sat_ratio < 0.92 {
        let text = if untagged {
            "Less saturated than sRGB intends: the display's gamut is smaller than sRGB in this direction."
        } else {
            "Less saturated than requested: this color lies outside what the display can show, \
             so it was clipped to the panel's limit. The measurement shows how far the panel \
             reaches in this direction."
        };
        return (text, Tone::Warning);
    }
    ("Similar saturation to the request, but a different hue.", Tone::Warning)
}

/// The conclusion when the color was converted with the display's profile: it
/// tests how well that profile describes the display.
fn verdict_on_profile(du_v: f64, sat_ratio: f64) -> (&'static str, Tone) {
    if du_v < MATCH_DISTANCE {
        (
            "Matches. The patch was converted with the display's profile, as a color-managed app \
             does, and the profile describes this panel well here.",
            Tone::Good,
        )
    } else if sat_ratio > 1.08 {
        (
            "More saturated than requested, although the patch was converted with the display's \
             profile. The panel's primaries are probably wider than the profile says.",
            Tone::Warning,
        )
    } else if sat_ratio < 0.92 {
        (
            "Less saturated than requested. Either this color lies outside what the display can \
             show and was cut off at its limit, or the panel's primaries are narrower than its \
             profile says.",
            Tone::Warning,
        )
    } else {
        (
            "Similar saturation to the request, but a different hue. The display's profile, which \
             the patch was converted with, may not describe this panel accurately.",
            Tone::Warning,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_converted_patch_judges_the_profile() {
        let ctx = Context::new();
        let request = Some(PatchColor::Untagged8([255, 0, 0]));
        let versus = |xy: Xy| {
            let insights = explain(&ctx, xy.to_xyz(50.0), request, None, Some(ColorHandling::App));
            insights.into_iter().find(|i| i.heading == "Versus requested color").unwrap()
        };
        let good = versus(Xy::new(0.64, 0.33));
        assert!(good.tone == Tone::Good && good.text.contains("converted with the display's profile"));
        let wide = versus(Xy::new(0.68, 0.32));
        assert!(wide.tone == Tone::Warning && wide.text.contains("wider than the profile says"), "{}", wide.text);
    }

    #[test]
    fn white_gets_cct_not_wavelength() {
        let ctx = Context::new();
        let insights = explain(&ctx, D65.to_xyz(120.0), None, None, None);
        assert!(insights.iter().any(|i| i.heading == "Color temperature"));
        assert!(!insights.iter().any(|i| i.heading == "Dominant wavelength"));
    }

    #[test]
    fn wide_gamut_red_is_flagged_as_oversaturated() {
        let ctx = Context::new();
        let p3_red = RgbSpace::display_p3().red.to_xyz(50.0);
        let insights = explain(&ctx, p3_red, Some(PatchColor::Untagged8([255, 0, 0])), None, Some(ColorHandling::Unmanaged));
        let versus = insights.iter().find(|i| i.heading == "Versus requested color").unwrap();
        assert_eq!(versus.tone, Tone::Warning);
        assert!(versus.text.contains("More saturated"), "{}", versus.text);
    }

    #[test]
    fn exact_srgb_red_matches() {
        let ctx = Context::new();
        let insights = explain(&ctx, Xy::new(0.64, 0.33).to_xyz(50.0), Some(PatchColor::Untagged8([255, 0, 0])), None, Some(ColorHandling::Windows));
        let versus = insights.iter().find(|i| i.heading == "Versus requested color").unwrap();
        assert_eq!(versus.tone, Tone::Good);
        assert!(versus.text.contains("Windows color management"), "{}", versus.text);
    }

    #[test]
    fn rec2020_red_on_p3_panel_is_clipped() {
        let ctx = Context::new();
        let p3_red = RgbSpace::display_p3().red.to_xyz(50.0);
        let req = PatchColor::Encoded {
            space: crate::color::patch_color::StandardSpace::Rec2020,
            rgb: [1.0, 0.0, 0.0],
        };
        let insights = explain(&ctx, p3_red, Some(req), None, Some(ColorHandling::Windows));
        let versus = insights.iter().find(|i| i.heading == "Versus requested color").unwrap();
        assert!(versus.text.contains("clipped"), "{}", versus.text);
    }

    #[test]
    fn p3_red_shown_as_srgb_red_is_called_out() {
        let ctx = Context::new();
        let req = PatchColor::Encoded {
            space: crate::color::patch_color::StandardSpace::DisplayP3,
            rgb: [1.0, 0.0, 0.0],
        };
        let versus = |xy: Xy| {
            let insights = explain(&ctx, xy.to_xyz(50.0), Some(req), None, Some(ColorHandling::Windows));
            insights.into_iter().find(|i| i.heading == "Versus requested color").unwrap().text
        };
        assert!(versus(Xy::new(0.64, 0.33)).contains("cut down to sRGB"));
        assert!(versus(Xy::new(0.68, 0.32)).contains("Matches the requested color"));
    }

    #[test]
    fn gray_reports_gamma() {
        let ctx = Context::new();
        let white = D65.to_xyz(200.0);
        let gray = D65.to_xyz(200.0 * (128.0f64 / 255.0).powf(2.2));
        let insights = explain(&ctx, gray, Some(PatchColor::Untagged8([128, 128, 128])), Some(white), None);
        let tone = insights.iter().find(|i| i.heading == "Tone curve").unwrap();
        assert!(tone.text.contains("gamma of 2.20"), "{}", tone.text);
    }

    #[test]
    fn darkness_is_explained() {
        let ctx = Context::new();
        let insights = explain(&ctx, Xyz::default(), None, None, None);
        assert!(insights.iter().any(|i| i.tone == Tone::Warning));
    }
}
