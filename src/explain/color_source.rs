//! Where does Windows get a display's color space from, and is it right?
//!
//! Under Auto Color Management, Windows converts every color to the panel's
//! own RGB. To do that it needs to know the panel's primaries and white. It
//! has two possible sources:
//!
//! * the **EDID**, the self-description every monitor sends over the cable;
//! * the **display profile** associated with the display in Color
//!   Management, if any. Microsoft documents that the default profile wins
//!   and the EDID is the fallback; profiles with an `MHC2` tag are the
//!   officially supported way to provision ACM.
//!
//! Neither is a measurement of *your* unit unless you made the profile. This
//! module compares both with the primaries the display check measured, and
//! predicts what sRGB colors would look like if Windows believed each one.
//! Comparing those predictions with the measured sRGB patches shows which
//! description Windows actually used.

use std::path::PathBuf;

use crate::color::icc::IccProfile;
use crate::color::rgb_space::{RgbSpace, TransferFunction};
use crate::color::xyz::{Xy, Xyz};
use crate::platform::edid::{self, EdidColor};
use crate::platform::{self, DxgiColorimetry, ProfileSetup};

use super::accuracy::SpaceResult;
use super::display_check::DisplayCheck;
use super::reading::{Insight, Tone};

/// Everything Windows could know about a display's colors.
#[derive(Debug, Clone, Default)]
pub struct DisplaySources {
    pub edid: Option<EdidColor>,
    pub setup: Option<ProfileSetup>,
    /// The default profile, parsed (file path and contents).
    pub profile: Option<(PathBuf, Result<IccProfile, String>)>,
    /// What Windows reports to apps through DXGI: the colorimetry it is using.
    pub dxgi: Option<DxgiColorimetry>,
    /// An installed profile whose primaries and luminance match DXGI's report.
    pub dxgi_match: Option<PathBuf>,
}

impl DisplaySources {
    /// Ask the OS (reads the EDID and the profile file; no changes).
    pub fn read(device_name: &str) -> DisplaySources {
        let setup = platform::profile_setup(device_name);
        let profile = setup.as_ref().and_then(|s| s.default_profile.clone()).map(|name| {
            let path = platform::color_directory().join(&name);
            let parsed = IccProfile::load(&path).map_err(|e| e.to_string());
            (path, parsed)
        });
        let dxgi = platform::dxgi_colorimetry(device_name);
        let dxgi_match = dxgi.as_ref().and_then(find_matching_profile);
        DisplaySources {
            edid: platform::edid(device_name).as_deref().and_then(edid::parse),
            setup,
            profile,
            dxgi,
            dxgi_match,
        }
    }

    /// The candidate descriptions of the panel, as color spaces.
    pub fn descriptions(&self) -> Vec<Description> {
        let mut out = Vec::new();
        if let Some(d) = &self.dxgi {
            out.push(Description {
                label: "Windows' report to apps (DXGI)".into(),
                space: space_from(d.red, d.green, d.blue, d.white),
            });
        }
        if let Some(e) = &self.edid {
            out.push(Description {
                label: "EDID (what the monitor reports)".into(),
                space: space_from(e.red, e.green, e.blue, e.white),
            });
        }
        if let Some((path, Ok(p))) = &self.profile
            && let (Some([r, g, b]), Some(w)) = (p.primaries(), p.white)
        {
            let name = path.file_stem().map_or_else(String::new, |s| s.to_string_lossy().into_owned());
            out.push(Description {
                label: format!("Profile \"{name}\""),
                space: space_from(r, g, b, w),
            });
        }
        out
    }
}

/// Look through the installed profiles for one whose primaries, white and
/// luminance match what DXGI reports: that is the profile Windows loaded.
pub fn find_matching_profile(dxgi: &DxgiColorimetry) -> Option<PathBuf> {
    let close = |a: Xy, b: Xy| (a.x - b.x).abs() < 0.0015 && (a.y - b.y).abs() < 0.0015;
    let entries = std::fs::read_dir(platform::color_directory()).ok()?;
    entries.flatten().map(|e| e.path()).find(|path| {
        let is_profile = path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("icm") || e.eq_ignore_ascii_case("icc"));
        if !is_profile {
            return false;
        }
        let Ok(p) = IccProfile::load(path) else { return false };
        let (Some([r, g, b]), Some(w)) = (p.primaries(), p.white) else { return false };
        let lum_ok = match (&p.mhc2, p.luminance) {
            (Some(m), _) => (m.max_nits - dxgi.max_nits).abs() < 1.0,
            (None, Some(l)) => (l - dxgi.max_nits).abs() < 1.0,
            _ => false,
        };
        lum_ok && close(r, dxgi.red) && close(g, dxgi.green) && close(b, dxgi.blue) && close(w, dxgi.white)
    })
}

/// One idea of what the panel's primaries and white are.
#[derive(Debug, Clone, PartialEq)]
pub struct Description {
    pub label: String,
    pub space: RgbSpace,
}

fn space_from(red: Xy, green: Xy, blue: Xy, white: Xy) -> RgbSpace {
    RgbSpace {
        name: "display",
        red,
        green,
        blue,
        white,
        transfer: TransferFunction::Srgb,
    }
}

/// The panel as the display check measured it.
pub fn measured(check: &DisplayCheck) -> Option<Description> {
    let t = check.triangle()?;
    Some(Description {
        label: "Measured (this unit, today)".into(),
        space: space_from(t.red, t.green, t.blue, check.white.xy()?),
    })
}

/// The descriptions to test: what Windows could have read, plus the
/// measured primaries as the "if Windows knew exactly" baseline.
pub fn candidates(sources: &DisplaySources, actual: &Description) -> Vec<Description> {
    let mut out = sources.descriptions();
    out.push(Description {
        label: "Exact (if Windows knew the measured primaries)".into(),
        space: actual.space.clone(),
    });
    out
}

/// Where a color lands if Windows believes the panel is `assumed` but it is
/// really `actual`: Windows converts the target to the panel RGB it thinks
/// is right (clamped to what the panel can do), and the real panel emits
/// that RGB with its real primaries.
pub fn predict(assumed: &RgbSpace, actual: &RgbSpace, target: Xyz) -> Option<Xy> {
    let rgb = assumed.xyz_to_rgb().apply(target.to_array()).map(|v| v.clamp(0.0, 1.0));
    Xyz::from_array(actual.rgb_to_xyz().apply(rgb)).xy()
}

/// The same primaries with a D65 white.
///
/// Measured whites under ACM sit at the panel's own white, not at sRGB's D65:
/// Windows sends sRGB white to the panel's full white without correcting it
/// (white correction would have to come from a calibration curve or MHC2).
/// So whatever white a description lists, Windows behaves as if the panel's
/// full white were D65, and the prediction uses that.
fn white_relative(space: &RgbSpace) -> RgbSpace {
    RgbSpace {
        white: crate::color::temperature::D65,
        ..space.clone()
    }
}

/// How well one description explains the measured sRGB colors.
#[derive(Debug, Clone, PartialEq)]
pub struct Hypothesis {
    pub label: String,
    /// Mean Δu′v′ between predicted and measured colors (lower = better fit).
    pub mean_error: f64,
    /// Patch name, predicted and measured chromaticity.
    pub patches: Vec<(String, Xy, Xy)>,
}

/// For each description, predict the sRGB test's colored patches and
/// compare with what was measured. Best fit first.
pub fn test_hypotheses(candidates: &[Description], actual: &Description, srgb: &SpaceResult) -> Vec<Hypothesis> {
    let mut out: Vec<Hypothesis> = candidates
        .iter()
        .filter_map(|c| {
            let patches: Vec<(String, Xy, Xy)> = srgb
                .patches
                .iter()
                .filter(|p| !p.patch.gray)
                .filter_map(|p| {
                    let target = p.target_xy?.to_xyz(p.target_y);
                    let predicted = predict(&white_relative(&c.space), &actual.space, target)?;
                    Some((p.patch.name.to_owned(), predicted, p.measured_xy?))
                })
                .collect();
            if patches.is_empty() {
                return None;
            }
            let mean_error = patches.iter().map(|(_, a, b)| a.to_uv().distance(b.to_uv())).sum::<f64>()
                / patches.len() as f64;
            Some(Hypothesis {
                label: c.label.clone(),
                mean_error,
                patches,
            })
        })
        .collect();
    out.sort_by(|a, b| a.mean_error.total_cmp(&b.mean_error));
    out
}

/// Plain-language findings about the display's color sources.
pub fn summarize(sources: &DisplaySources, actual: Option<&Description>, hypotheses: &[Hypothesis]) -> Vec<Insight> {
    let mut out = Vec::new();
    let uv_gap = |a: Xy, b: Xy| a.to_uv().distance(b.to_uv());

    match &sources.edid {
        Some(e) if e.green_blue_swapped() => out.push(Insight::new(
            "The EDID lists green and blue the wrong way round",
            format!(
                "{} reports a \"green\" at xy {:.3}, {:.3} and a \"blue\" at {:.3}, {:.3}: the two \
                 are swapped, a manufacturing mistake. Any software that trusts the EDID, including \
                 Windows Auto Color Management with no profile installed, would turn greens blue \
                 and blues green on this display. A profile (or leaving ACM off) avoids it.",
                e.label(),
                e.green.x,
                e.green.y,
                e.blue.x,
                e.blue.y
            ),
            Tone::Warning,
        )),
        Some(e) => {
            let mut text = format!(
                "{} reports red {:.3}, {:.3}, green {:.3}, {:.3}, blue {:.3}, {:.3}, white {:.4}, \
                 {:.4}. These are typed in by the manufacturer for the model, not measured on \
                 your unit.",
                e.label(),
                e.red.x,
                e.red.y,
                e.green.x,
                e.green.y,
                e.blue.x,
                e.blue.y,
                e.white.x,
                e.white.y
            );
            if let Some(m) = actual {
                let gaps = [
                    uv_gap(e.red, m.space.red),
                    uv_gap(e.green, m.space.green),
                    uv_gap(e.blue, m.space.blue),
                ];
                let worst = gaps.iter().cloned().fold(0.0, f64::max);
                text += &format!(
                    " Compared with the measured primaries they are off by up to Δu′v′ {worst:.3} \
                     (about 0.004 is a just-visible shift)."
                );
            }
            out.push(Insight::new("What the monitor says about itself (EDID)", text, Tone::Info));
        }
        None => {}
    }

    match (&sources.setup, &sources.profile) {
        (Some(s), None) if s.profiles.is_empty() => out.push(Insight::new(
            "No display profile",
            "No profile is associated with this display, so Windows takes its primaries from the \
             EDID.",
            Tone::Info,
        )),
        (Some(s), None) => out.push(Insight::new(
            "Profiles associated, none default",
            format!("{} profile(s) are listed for this display but none is the default.", s.profiles.len()),
            Tone::Info,
        )),
        (_, Some((path, Ok(p)))) => {
            let name = path.file_name().map_or_else(String::new, |s| s.to_string_lossy().into_owned());
            let kind = match &p.mhc2 {
                Some(m) => format!(
                    "It has an MHC2 tag (Windows' hardware color data: {:.1}–{:.0} cd/m², {} matrix, \
                     {}-entry curves), the officially supported way to describe a display to ACM.",
                    m.min_nits,
                    m.max_nits,
                    if m.matrix_is_identity() { "identity" } else { "non-identity" },
                    m.lut_size
                ),
                None => "It is a classic ICC profile without an MHC2 tag. Windows documents that the \
                         default profile defines the display's color space for ACM; community tests \
                         report that without MHC2 only some of it is used. The test below checks \
                         what happened on your machine."
                    .into(),
            };
            let vcgt = if p.has_vcgt {
                " It also carries a calibration curve (vcgt) for the graphics card."
            } else {
                ""
            };
            out.push(Insight::new(format!("Default profile: {name}"), format!("{kind}{vcgt}"), Tone::Info));
        }
        (_, Some((path, Err(e)))) => out.push(Insight::new(
            "The default profile could not be read",
            format!("{}: {e}", path.display()),
            Tone::Warning,
        )),
        (None, None) => {}
    }

    if let Some(d) = &sources.dxgi {
        let text = match &sources.dxgi_match {
            Some(path) => format!(
                "Windows reports red {:.4}, {:.4}, green {:.4}, {:.4}, blue {:.4}, {:.4}, white \
                 {:.4}, {:.4}, {:.3}–{:.0} cd/m². These match the installed profile {} exactly, \
                 so that is the profile Windows has loaded for this display, whatever the \
                 association lists say.",
                d.red.x, d.red.y, d.green.x, d.green.y, d.blue.x, d.blue.y, d.white.x, d.white.y,
                d.min_nits, d.max_nits,
                path.file_name().map_or_else(String::new, |s| s.to_string_lossy().into_owned())
            ),
            None => format!(
                "Windows reports red {:.4}, {:.4}, green {:.4}, {:.4}, blue {:.4}, {:.4}, white \
                 {:.4}, {:.4}, {:.3}–{:.0} cd/m² to apps (DXGI). This is the closest thing to \
                 \"what ACM is using\" that Windows exposes.",
                d.red.x, d.red.y, d.green.x, d.green.y, d.blue.x, d.blue.y, d.white.x, d.white.y,
                d.min_nits, d.max_nits
            ),
        };
        out.push(Insight::new("What Windows says it is using", text, Tone::Info));
    }

    if let [best, rest @ ..] = hypotheses
        && let Some(second) = rest.first()
    {
        let clear = second.mean_error > best.mean_error * 1.5 + 0.001;
        out.push(Insight::new(
            if clear {
                format!("Windows behaved as if the panel were: {}", best.label)
            } else {
                "The measured sRGB colors don't single out one description".to_owned()
            },
            format!(
                "Each description predicts where sRGB's colors should land if Windows believed it. \
                 Mean error against the measured sRGB patches: {}. {}",
                hypotheses
                    .iter()
                    .map(|h| format!("{} Δu′v′ {:.4}", h.label, h.mean_error))
                    .collect::<Vec<_>>()
                    .join("; "),
                if clear {
                    "The best fit is the description Windows was using when the sRGB test ran."
                } else {
                    "The descriptions are too similar to tell apart from these colors."
                }
            ),
            if clear { Tone::Good } else { Tone::Info },
        ));
    }
    out
}

/// What changing the profile did, from the sRGB test before and after.
pub fn profile_effect(with: &SpaceResult, without: &SpaceResult) -> Insight {
    let shifts: Vec<f64> = with
        .patches
        .iter()
        .zip(&without.patches)
        .filter_map(|(a, b)| Some(a.measured_xy?.to_uv().distance(b.measured_xy?.to_uv())))
        .collect();
    let mean = shifts.iter().sum::<f64>() / shifts.len().max(1) as f64;
    let max = shifts.iter().cloned().fold(0.0, f64::max);
    if max < 0.002 {
        Insight::new(
            "Changing the profile changed nothing",
            format!(
                "Every color landed in the same place with both profile settings (largest shift Δu′v′ {max:.4}, about the instrument's repeatability). Windows is not using the profile's primaries or calibration curve here. If the colors also don't match the EDID's prediction, Windows or the graphics driver gets the panel's colorimetry from somewhere else."
            ),
            Tone::Info,
        )
    } else {
        Insight::new(
            "The profile setting changes the colors",
            format!(
                "With the other profile setting, colors moved by Δu′v′ {mean:.4} on average (up to {max:.4}), so Windows uses the profile."
            ),
            Tone::Good,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::temperature::D65;

    #[test]
    fn correct_description_reproduces_the_target() {
        let srgb = RgbSpace::srgb();
        let panel = space_from(Xy::new(0.68, 0.31), Xy::new(0.20, 0.71), Xy::new(0.15, 0.05), D65);
        let target = srgb.red.to_xyz(0.2126);
        let landed = predict(&panel, &panel, target).unwrap();
        assert!(landed.to_uv().distance(srgb.red.to_uv()) < 1e-6);
    }

    #[test]
    fn wrong_description_shifts_colors() {
        let srgb = RgbSpace::srgb();
        let panel = space_from(Xy::new(0.68, 0.31), Xy::new(0.20, 0.71), Xy::new(0.15, 0.05), D65);
        // Windows thinks the panel is plain sRGB: no conversion, so sRGB red
        // comes out as the panel's own (redder) red.
        let landed = predict(&srgb, &panel, srgb.red.to_xyz(0.2126)).unwrap();
        assert!(landed.to_uv().distance(panel.red.to_uv()) < 1e-6);
    }
}
