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

use std::path::{Path, PathBuf};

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
    /// Where DXGI's numbers come from, if they match a source we can read.
    pub dxgi_match: Option<DxgiSource>,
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
        let edid = platform::edid(device_name).as_deref().and_then(edid::parse);
        let default_path = profile.as_ref().map(|(p, _)| p.clone());
        let dxgi_match = dxgi.as_ref().and_then(|d| identify_dxgi(d, edid.as_ref(), default_path.as_deref()));
        DisplaySources {
            edid,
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

/// Where the colorimetry Windows reports (DXGI) was taken from.
#[derive(Debug, Clone, PartialEq)]
pub enum DxgiSource {
    /// The EDID (or DisplayID) the monitor sends.
    Edid,
    /// A profile with an MHC2 tag: its primary tags.
    Mhc2Profile(PathBuf),
    /// A classic matrix profile: its rXYZ/gXYZ/bXYZ tags, adaptation undone.
    ProfileMatrix(PathBuf),
    /// A LUT profile's `A2B0` table corners, still relative to D50.
    ProfileTableD50(PathBuf),
}

impl DxgiSource {
    /// One line for the displays list.
    pub fn label(&self) -> String {
        let name = |p: &Path| p.file_name().map_or_else(String::new, |s| s.to_string_lossy().into_owned());
        match self {
            DxgiSource::Edid => "matches the EDID".into(),
            DxgiSource::Mhc2Profile(p) => format!("matches the MHC2 profile {}", name(p)),
            DxgiSource::ProfileMatrix(p) => format!("matches the primaries of profile {}", name(p)),
            DxgiSource::ProfileTableD50(p) => {
                format!("matches the table corners of profile {}, still D50-adapted: Windows is using the wrong primaries", name(p))
            }
        }
    }
}

fn close(a: Xy, b: Xy) -> bool {
    (a.x - b.x).abs() < 0.0015 && (a.y - b.y).abs() < 0.0015
}

/// Compare DXGI's report with each source Windows could have used: the
/// default profile, the EDID, then every installed profile (a profile can
/// be loaded without being listed, as ColorMaster's was).
pub fn identify_dxgi(dxgi: &DxgiColorimetry, edid: Option<&EdidColor>, default_profile: Option<&Path>) -> Option<DxgiSource> {
    let check = |path: &Path| -> Option<DxgiSource> {
        let p = IccProfile::load(path).ok()?;
        let white_ok = p.white.is_some_and(|w| close(w, dxgi.white));
        let nits = p.mhc2.as_ref().map(|m| m.max_nits).or(p.luminance);
        let lum_ok = nits.is_some_and(|l| (l - dxgi.max_nits).abs() < 1.0);
        if !(white_ok && lum_ok) {
            return None;
        }
        let same = |[r, g, b]: [Xy; 3]| close(r, dxgi.red) && close(g, dxgi.green) && close(b, dxgi.blue);
        if p.primaries().is_some_and(same) {
            return Some(match p.mhc2 {
                Some(_) => DxgiSource::Mhc2Profile(path.to_path_buf()),
                None => DxgiSource::ProfileMatrix(path.to_path_buf()),
            });
        }
        p.table_corners.is_some_and(same).then(|| DxgiSource::ProfileTableD50(path.to_path_buf()))
    };
    if let Some(found) = default_profile.and_then(check) {
        return Some(found);
    }
    if let Some(e) = edid
        && close(e.red, dxgi.red)
        && close(e.green, dxgi.green)
        && close(e.blue, dxgi.blue)
    {
        return Some(DxgiSource::Edid);
    }
    let entries = std::fs::read_dir(platform::color_directory()).ok()?;
    entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("icm") || e.eq_ignore_ascii_case("icc")))
        .find_map(|p| check(&p))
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
                None => "It is a classic ICC profile without an MHC2 tag. Windows still takes the \
                         display's primaries, white and luminance from it (see Windows' report \
                         below), but not its calibration curves."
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
        let report = format!(
            "Windows reports red {:.4}, {:.4}, green {:.4}, {:.4}, blue {:.4}, {:.4}, white \
             {:.4}, {:.4}, {:.3}–{:.0} cd/m² to apps (DXGI), the closest thing to \"what ACM \
             is using\" that Windows exposes.",
            d.red.x, d.red.y, d.green.x, d.green.y, d.blue.x, d.blue.y, d.white.x, d.white.y,
            d.min_nits, d.max_nits
        );
        let name = |p: &Path| p.file_name().map_or_else(String::new, |s| s.to_string_lossy().into_owned());
        let (source, tone) = match &sources.dxgi_match {
            Some(DxgiSource::Edid) => (
                " They match the EDID the monitor sends, so Windows has no profile data for it.".to_string(),
                Tone::Info,
            ),
            Some(DxgiSource::Mhc2Profile(p)) => (
                format!(
                    " They match the MHC2 profile {} exactly, so that is the profile Windows has \
                     loaded, whatever the association lists say.",
                    name(p)
                ),
                Tone::Info,
            ),
            Some(DxgiSource::ProfileMatrix(p)) => {
                (format!(" They match the primaries in profile {}.", name(p)), Tone::Info)
            }
            Some(DxgiSource::ProfileTableD50(p)) => (
                format!(
                    " They match pure red, green and blue looked up in the main table of profile \
                     {}, but as stored, relative to D50, without undoing the adaptation. The \
                     profile's real primaries are the ones in the Profile row; Windows' green and \
                     blue are off by the D50 shift. See the ACM topic, \"The D50 oddity\", and the \"Chromatic adaptation and D50\" topic.",
                    name(p)
                ),
                Tone::Warning,
            ),
            None => (" They match none of the sources colorprobe can read.".to_string(), Tone::Info),
        };
        out.push(Insight::new("What Windows says it is using", report + &source, tone));
    }

    if let Some(warning) = d50_warning(sources, hypotheses) {
        out.push(warning);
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

/// Colors that show the D50 mistake: the primaries, the secondaries, and
/// the blue-violets where it is largest (8-bit sRGB).
const D50_PROBES: [(&str, [u8; 3]); 8] = [
    ("red", [255, 0, 0]),
    ("green", [0, 255, 0]),
    ("blue", [0, 0, 255]),
    ("cyan", [0, 255, 255]),
    ("magenta", [255, 0, 255]),
    ("yellow", [255, 255, 0]),
    ("blue-violet 51,0,255", [51, 0, 255]),
    ("deep violet 34,0,204", [34, 0, 204]),
];

/// When Windows took a LUT profile's primaries without undoing the D50
/// adaptation, say so plainly: how far off its primaries are, how far that
/// moves colors, and whether the measurements confirm Windows converts with
/// them.
fn d50_warning(sources: &DisplaySources, hypotheses: &[Hypothesis]) -> Option<Insight> {
    let Some(DxgiSource::ProfileTableD50(_)) = &sources.dxgi_match else { return None };
    let d = sources.dxgi.as_ref()?;
    let Some((_, Ok(profile))) = &sources.profile else { return None };
    let ([r, g, b], white) = (profile.primaries()?, profile.white?);
    let gap = |a: Xy, b: Xy| a.to_uv().distance(b.to_uv());
    let shifts = [("red", gap(d.red, r)), ("green", gap(d.green, g)), ("blue", gap(d.blue, b))];

    // Where sRGB colors land when Windows converts with its numbers instead
    // of the real ones, on a panel that really has the profile's primaries.
    let real = space_from(r, g, b, white);
    let windows = space_from(d.red, d.green, d.blue, d.white);
    let srgb = RgbSpace::srgb();
    let effects: Vec<(&str, f64)> = D50_PROBES
        .iter()
        .filter_map(|(name, rgb)| {
            let linear = rgb.map(|v| srgb.transfer.decode(f64::from(v) / 255.0));
            let target = Xyz::from_array(srgb.rgb_to_xyz().apply(linear));
            let right = predict(&white_relative(&real), &real, target)?;
            let wrong = predict(&white_relative(&windows), &real, target)?;
            Some((*name, gap(right, wrong)))
        })
        .collect();
    let worst = effects.iter().cloned().fold(("", 0.0), |a, b| if b.1 > a.1 { b } else { a });

    let fit = |prefix: &str| hypotheses.iter().find(|h| h.label.starts_with(prefix)).map(|h| h.mean_error);
    let evidence = match (fit("Windows' report"), fit("Profile")) {
        (Some(w), Some(p)) if w < p => format!(
            " Your measured sRGB colors confirm it: they fit Windows' numbers (Δu′v′ {w:.4}) \
             better than the profile's real primaries (Δu′v′ {p:.4}), so ACM really converts \
             with the wrong primaries, it doesn't only report them."
        ),
        (Some(w), Some(p)) => format!(
            " This time the measured sRGB colors fit the profile's real primaries (Δu′v′ {p:.4}) \
             at least as well as Windows' numbers (Δu′v′ {w:.4}). If ACM was just switched on or \
             the profile just changed, Windows may still be using older numbers; switch ACM off \
             and on and run the check again."
        ),
        _ => " Run the sRGB test to see whether your measurements confirm it.".to_owned(),
    };

    Some(Insight::new(
        "Windows is using the wrong primaries for this display",
        format!(
            "The default profile is a LUT profile. Windows took its primaries from the profile's \
             table without undoing the D50 adaptation every ICC profile applies, so they are off \
             from the profile's real primaries by Δu′v′ {} (about 0.004 is a just-visible shift). \
             Converting with these numbers moves sRGB colors by up to Δu′v′ {:.4} ({}), mostly \
             in blues and violets.{evidence}\n\nThis is Windows' mistake, not your \
             calibration's. Profiles Windows reads correctly: one with an MHC2 tag, or possibly \
             a matrix (curves + matrix) profile; this check shows which numbers Windows took. \
             See the ACM topic, \"The D50 oddity\", and the \"Chromatic adaptation and D50\" topic.",
            shifts.iter().map(|(n, s)| format!("{s:.4} for {n}")).collect::<Vec<_>>().join(", "),
            worst.1,
            worst.0,
        ),
        Tone::Warning,
    ))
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
                "Every color landed in the same place with both profile settings (largest shift Δu′v′ {max:.4}, about the instrument's repeatability). Either both profiles describe the display alike, or Windows had not reloaded the profile yet: it reads a new default reliably when the setting is changed in Windows Settings or advanced color is switched off and on."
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
    fn warns_when_windows_uses_d50_table_corners() {
        let xy = Xy::new;
        let profile = IccProfile {
            description: None,
            red: Some(xy(0.6851, 0.3088)),
            green: Some(xy(0.2032, 0.7131)),
            blue: Some(xy(0.1499, 0.0510)),
            white: Some(xy(0.3130, 0.3302)),
            luminance: Some(121.0),
            has_vcgt: true,
            vcgt: None,
            mhc2: None,
            table_corners: Some([xy(0.6878, 0.3094), xy(0.2239, 0.7047), xy(0.1554, 0.0543)]),
            shaper: None,
            tags: Vec::new(),
        };
        let path = PathBuf::from("display.icm");
        let sources = DisplaySources {
            edid: None,
            setup: None,
            profile: Some((path.clone(), Ok(profile))),
            dxgi: Some(DxgiColorimetry {
                red: xy(0.6878, 0.3094),
                green: xy(0.2239, 0.7047),
                blue: xy(0.1554, 0.0543),
                white: xy(0.3130, 0.3302),
                min_nits: 0.0,
                max_nits: 121.0,
                max_full_frame_nits: 121.0,
                bits_per_color: 8,
                color_space: 0,
            }),
            dxgi_match: Some(DxgiSource::ProfileTableD50(path)),
        };
        let hypotheses = [
            Hypothesis { label: "Windows' report to apps (DXGI)".into(), mean_error: 0.005, patches: Vec::new() },
            Hypothesis { label: "Profile \"display\"".into(), mean_error: 0.009, patches: Vec::new() },
        ];
        let w = d50_warning(&sources, &hypotheses).expect("a warning");
        assert_eq!(w.tone, Tone::Warning);
        assert!(w.text.contains("really converts"), "{}", w.text);
        assert!(w.text.contains("blue-violet") || w.text.contains("violet") || w.text.contains("blue"));
    }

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
