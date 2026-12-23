//! Calibrating a display with an MHC2 profile, as a sequence of measurement
//! batches. Whoever drives it (the command line or the GUI) shows each
//! batch's patches, measures them, and hands the readings back; this module
//! decides what to measure next and changes the display's color profile in
//! between.
//!
//! The run changes the display's default color profile three times, and
//! [`Flow::abort`] puts the previous default back:
//!
//! 1. a temporary pass-through profile, to measure the bare panel;
//! 2. a first calibrated profile, to see what Windows actually does with it;
//! 3. the refined calibrated profile, which stays as the default. It also
//!    corrects the grays measured through the first one.
//!
//! Optionally, between 1 and 2, the user first adjusts white with the
//! monitor's own RGB sliders while the same batch of one white patch repeats
//! ([`Flow::white_balance`]), until [`Flow::finish_white_adjustment`].
//!
//! In SDR this works with or without Auto Color Management, and gives the same
//! kind of profile (see [`crate::color::mhc2_calibration`]). Only the checks
//! differ: without ACM, sRGB patches reach the panel unconverted, so accuracy
//! is measured with the values a color-managed app would send.
//!
//! The previous default stays associated with the display, so it can be
//! chosen again in Settings → Display → Color profile.

use std::fmt::Write as _;
use std::path::PathBuf;
use std::time::Duration;

use crate::color::icc::IccProfile;
use crate::color::icc_write::DisplayProfile;
use crate::color::matrix::Mat3;
use crate::color::mhc2_calibration::{self as cal, DeviceSpace, GrayCorrection, NativeMeasurements, NativeModel, Reading, Targets, WhiteTarget};
use crate::color::mhc2_hdr::{self as hdr, HdrMeasurements, HdrModel};
use crate::color::patch_color::PatchColor;
use crate::color::rgb_space::TransferFunction;
use crate::color::temperature::D65;
use crate::color::white_balance::{HdrLevel, WhiteBalance};
use crate::color::xyz::{Xy, Xyz};
use crate::color::gamut::Triangle;
use crate::explain::accuracy::{self, SpaceResult, TestSpace};
use crate::explain::color_source::{DisplaySources, DxgiSource};
use crate::explain::gray_tint::GrayTint;
use crate::explain::tone_curve::{SDR_CODES, ToneCurve};
use crate::platform::{self, ColorMode, DisplayInfo};

/// Signal levels (8-bit) measured for each channel of the bare panel.
const LEVELS: [u8; 19] = [8, 16, 24, 32, 40, 48, 64, 80, 96, 112, 128, 144, 160, 176, 192, 208, 224, 240, 255];
/// The gray that shows whether Windows applies a new profile's curves.
const CHECK_GRAY: u8 = 128;
/// The other grays measured through pass 1, to correct their tint.
const REFINE_GRAYS: [u8; 15] = [24, 32, 40, 48, 64, 80, 96, 112, 144, 160, 176, 192, 208, 224, 240];
/// Time for Windows to load a newly associated profile.
pub const PROFILE_SETTLE: Duration = Duration::from_secs(4);
/// Time for the screen to go from SDR white to the HDR gray while adjusting.
const HDR_GRAY_SETTLE: Duration = Duration::from_millis(1500);
/// Time for the monitor to settle after the last slider change.
const WHITE_SETTLE: Duration = Duration::from_secs(3);
/// Give up if Windows hasn't loaded a new profile after this long.
pub const PROFILE_TIMEOUT: Duration = Duration::from_secs(60);
/// If Windows still hasn't loaded it after this long, set it as the default
/// and reload once more: Windows sometimes misses the first change, notably
/// on a display that had no profile at all before.
pub const PROFILE_NUDGE: Duration = Duration::from_secs(15);

/// A profile Windows must have loaded before a batch is measured.
#[derive(Debug, Clone, PartialEq)]
pub struct ProfileWait {
    pub device: String,
    pub name: String,
    /// The red primary the profile declares, which Windows reports (DXGI)
    /// once the profile is in use. `None` where DXGI doesn't follow the
    /// profile (some displays without Auto Color Management go on reporting
    /// what the monitor says about itself): then only the default is checked.
    pub red: Option<Xy>,
    /// Whether the profile is for HDR (the advanced color list).
    pub hdr: bool,
    /// Whether [`ProfileWait::nudge`] has run.
    pub nudged: bool,
}

impl ProfileWait {
    /// Is Windows using the profile yet?
    pub fn loaded(&self) -> bool {
        let is_default = || {
            platform::profile_setup(&self.device)
                .and_then(|s| s.default_profile)
                .is_some_and(|p| p.eq_ignore_ascii_case(&self.name))
        };
        let Some(red) = self.red else { return is_default() };
        (self.hdr || is_default())
            && platform::dxgi_colorimetry(&self.device)
            .is_some_and(|d| (d.red.x - red.x).abs() < 0.002 && (d.red.y - red.y).abs() < 0.002)
    }

    /// Ask Windows again to use the profile, once: make another associated
    /// profile the default for a moment, then this one again (setting the
    /// same default twice can be ignored), and reload the display's color
    /// pipeline (the screen blanks briefly). Errors are ignored;
    /// [`ProfileWait::loaded`] decides.
    pub fn nudge(&mut self) {
        if self.nudged {
            return;
        }
        self.nudged = true;
        if !self.hdr {
            let profiles = platform::profile_setup(&self.device).map(|s| s.profiles).unwrap_or_default();
            if let Some(other) = profiles.iter().find(|p| !p.eq_ignore_ascii_case(&self.name)) {
                let _ = platform::set_default_association(&self.device, other, false);
                std::thread::sleep(Duration::from_secs(1));
            }
        }
        let _ = platform::set_default_association(&self.device, &self.name, self.hdr);
        let _ = platform::reload_active_profile(&self.device);
    }

    /// Why the wait gave up, for the error message.
    pub fn failure(&self) -> String {
        let Some(red) = self.red else {
            let now = platform::profile_setup(&self.device).and_then(|s| s.default_profile);
            return format!("Windows reports {} as the default profile.", now.as_deref().unwrap_or("no profile"));
        };
        match platform::dxgi_colorimetry(&self.device) {
            Some(d) => format!(
                "Windows still reports red at ({:.4}, {:.4}); with the new profile it would be ({:.4}, {:.4}).",
                d.red.x, d.red.y, red.x, red.y
            ),
            None => "Windows doesn't report this display's colors.".into(),
        }
    }
}

/// Patches to show and measure, in order.
pub struct Batch {
    /// What this batch is for, for progress displays.
    pub title: &'static str,
    pub patches: Vec<(String, PatchColor)>,
    /// Wait this long before the first patch (a profile was just changed).
    pub settle_first: Duration,
    /// Before measuring, wait until Windows uses this profile. Measuring
    /// with the previous profile still active would spoil the calibration.
    pub wait_for: Option<ProfileWait>,
}

/// What to do besides the calibration itself.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Steps {
    /// Don't measure the "before" accuracy.
    pub skip_baseline: bool,
    /// Let the user adjust white and brightness on the display first (when
    /// aiming for D65, as HDR always does).
    pub adjust_white: bool,
    /// The brightness to aim for in that step, in cd/m². It guides the user;
    /// the profile itself doesn't change the display's brightness.
    pub target_nits: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Baseline,
    /// The primaries and white, to base the slider advice on.
    WhiteStart,
    /// White again and again while the user moves the sliders.
    WhiteAdjust,
    Native,
    Primaries,
    After,
    Done,
}

pub struct Flow {
    device: String,
    display_name: String,
    targets: Targets,
    pass_name: String,
    first_name: String,
    final_name: String,
    previous: Option<String>,
    /// Profiles this run installed, in order.
    installed: Vec<String>,
    phase: Phase,
    steps: Steps,
    /// The panel's primaries, for the slider advice.
    white_primaries: Option<[Xyz; 3]>,
    /// White before any adjustment, and now.
    white_start: Option<WhiteBalance>,
    white_now: Option<WhiteBalance>,
    /// The user is done adjusting white.
    white_done: bool,
    /// In HDR, measured / requested light while the user adjusts.
    hdr_level: Option<HdrLevel>,
    baseline: Option<SpaceResult>,
    /// sRGB accuracy through the finished profile.
    after: Option<SpaceResult>,
    /// Grays through the finished profile.
    tone: Option<ToneCurve>,
    model: Option<NativeModel>,
    /// SDR: the RGB space the pass 1 profile declares.
    space: Option<DeviceSpace>,
    /// HDR: the pass 1 matrix.
    first: Option<Mat3>,
    target: Option<Mat3>,
    report: String,
    /// Calibrating Windows' HDR mode rather than SDR.
    hdr: bool,
    /// SDR without Auto Color Management: Windows passes values through, and
    /// apps do any color conversion.
    unmanaged: bool,
    /// Without ACM: whether DXGI reported the default profile's primaries
    /// before the last profile change, so it can tell when the next applies.
    dxgi_tracked: bool,
    /// Whether pass 1 was already re-applied once because it didn't take.
    applied_retried: bool,
    /// The first white reading of the white adjustment, if it was measured
    /// a second time.
    start_white: Option<Xyz>,
    /// How to tell that Windows uses the pass 1 profile.
    first_wait: Option<ProfileWait>,
    /// How to repeat the final measurement, once, if Windows wasn't applying
    /// the final profile.
    final_check: Option<(ProfileWait, Vec<(String, PatchColor)>)>,
    built_in: bool,
    /// SDR white in HDR mode (cd/m²): the patch window's scRGB 1.0.
    sdr_white: f64,
    hdr_model: Option<HdrModel>,
    /// The sRGB reference colors as measured through the pass-through.
    hdr_bare: Option<[Xyz; 3]>,
    /// The HDR primaries check has been measured a second time.
    hdr_remeasured: bool,
    /// White and gray 128 as measured on the bare panel (black subtracted).
    /// Some panels don't add up: their gray is brighter or darker than the
    /// sum of their channels predicts, so the check uses these.
    bare_gray: Option<(Xyz, Xyz)>,
    /// The graphics card curves in use before an HDR calibration. An earlier
    /// HDR calibration may have been measured with them, so they come back
    /// with it.
    ramp_before: Option<platform::GammaRamp>,
    /// What Windows reported before the run (HDR pass-through metadata).
    dxgi: Option<platform::DxgiColorimetry>,
}

impl Flow {
    /// Check the display can be calibrated and return the first batch. With
    /// `skip_baseline`, this already installs the pass-through profile.
    pub fn start(display: &DisplayInfo, targets: Targets, steps: Steps) -> Result<(Flow, Batch), String> {
        let hdr = display.mode == ColorMode::Hdr;
        let steps = Steps {
            // Aiming for the panel's own white, there is nothing to aim the sliders at.
            adjust_white: steps.adjust_white && (hdr || targets.white == WhiteTarget::D65),
            ..steps
        };
        let sdr_white = display.sdr_white_nits.unwrap_or(0.0);
        match display.mode {
            ColorMode::AutoColorManaged => {}
            ColorMode::Hdr if sdr_white <= 0.0 => {
                return Err("Windows didn't report this display's SDR white level, which HDR patches need.".into());
            }
            ColorMode::Hdr => {}
            ColorMode::Sdr => {
                if platform::mhc2_capabilities(&display.device_name).is_some_and(|c| !c.supported) {
                    return Err("The graphics driver doesn't support Windows' hardware calibration (MHC2) on this \
                         display, so a profile could not correct it."
                        .into());
                }
            }
        }
        // On a display that has never had a profile set in Settings, Windows
        // reads the system-wide list, and doesn't always act on changes made
        // there. Settings switches a display to the user's own list when a
        // profile is added; do the same, copying the associations over.
        let switched = !hdr && platform::use_per_user_profiles(&display.device_name).unwrap_or(false);
        let stamp = timestamp();
        let short = display.friendly_name.trim().replace(|c: char| !c.is_ascii_alphanumeric(), "");
        let short = if short.is_empty() { "display".to_owned() } else { short };
        let previous = if hdr {
            platform::hdr_default_profile(&display.device_name)
        } else {
            platform::profile_setup(&display.device_name).and_then(|s| s.default_profile)
        };
        let mut flow = Flow {
            device: display.device_name.clone(),
            display_name: display.short_name(),
            targets,
            pass_name: format!("colorprobe passthrough {stamp}.icc"),
            first_name: format!("colorprobe {short} {stamp} (pass 1).icc"),
            final_name: format!("colorprobe {short} {stamp}.icc"),
            previous,
            installed: Vec::new(),
            phase: Phase::Baseline,
            steps,
            white_primaries: None,
            white_start: None,
            white_now: None,
            white_done: false,
            hdr_level: None,
            baseline: None,
            after: None,
            tone: None,
            model: None,
            space: None,
            first: None,
            target: None,
            report: String::new(),
            hdr,
            unmanaged: display.mode == ColorMode::Sdr,
            dxgi_tracked: false,
            applied_retried: false,
            start_white: None,
            first_wait: None,
            final_check: None,
            built_in: display.built_in,
            sdr_white,
            hdr_model: None,
            hdr_bare: None,
            hdr_remeasured: false,
            bare_gray: None,
            ramp_before: platform::gamma_ramp(&display.device_name).filter(|_| hdr),
            dxgi: platform::dxgi_colorimetry(&display.device_name),
        };
        if hdr {
            let _ = writeln!(
                flow.report,
                "Calibrating {} in HDR: PQ tone tracking, D65 white, SDR white {:.0} cd/m²",
                flow.display_name, sdr_white
            );
        } else {
            let how = if flow.unmanaged { ", without Auto Color Management" } else { "" };
            let _ = writeln!(flow.report, "Calibrating {} to {}{how}", flow.display_name, describe(targets));
        }
        if switched {
            let _ = writeln!(flow.report, "Switched {} to your own profile list (\"Use my settings for this device\"), as Settings does.", flow.display_name);
        }
        let _ = writeln!(flow.report, "Previous default profile: {}", flow.previous.as_deref().unwrap_or("none"));
        if steps.skip_baseline {
            let batch = flow.begin_bare_panel()?;
            Ok((flow, batch))
        } else {
            let batch = Batch {
                title: "Before: sRGB accuracy",
                patches: srgb_patches(),
                settle_first: Duration::from_millis(1500),
                wait_for: None,
            };
            Ok((flow, batch))
        }
    }

    /// Hand back the readings of the last batch. Returns the next batch, or
    /// `None` when the calibration is finished. On an error, call [`abort`].
    ///
    /// [`abort`]: Flow::abort
    pub fn advance(&mut self, readings: &[Xyz]) -> Result<Option<Batch>, String> {
        if self.hdr {
            return self.advance_hdr(readings);
        }
        match self.phase {
            Phase::Baseline => {
                self.baseline = Some(accuracy::evaluate(TestSpace::Srgb8, readings, None));
                if let Some(white) = readings.first() {
                    let _ = writeln!(self.report, "Before, through the previous profile: white {}  {:.1} cd/m²", fmt_xy(white.xy()), white.y);
                }
                self.begin_bare_panel().map(Some)
            }
            Phase::WhiteStart => {
                let [r, g, b, white] = readings else { return Err("expected 4 readings".into()) };
                // Windows can go on applying the previous profile's correction
                // for a while after the pass-through becomes the default. If
                // there was one, ask Windows again and measure a second time.
                if !self.hdr && self.start_white.is_none() && self.previous_corrects() {
                    self.start_white = Some(*white);
                    let mut wait = self.passthrough_wait()?;
                    wait.nudge();
                    return Ok(Some(white_start_batch(wait)));
                }
                if let (Some(first), Some(a), Some(b)) = (self.start_white, self.start_white.and_then(|w| w.uv()), white.uv()) {
                    let moved = a.distance(b);
                    if moved > 0.002 || (white.y - first.y).abs() > 0.02 * first.y {
                        let _ = writeln!(
                            self.report,
                            "The first white reading (Δu′v′ {moved:.4} away) was still through the previous profile; \
                             asked Windows again and used the second."
                        );
                    }
                }
                self.white_primaries = Some([*r, *g, *b]);
                let start = self.judge_white(*white)?;
                self.white_start = Some(start);
                self.phase = Phase::WhiteAdjust;
                Ok(Some(white_batch()))
            }
            Phase::WhiteAdjust => {
                let &[white] = readings else { return Err("expected 1 reading".into()) };
                self.judge_white(white)?;
                if !self.white_done {
                    return Ok(Some(white_batch()));
                }
                self.report_white_adjustment();
                self.phase = Phase::Native;
                // The monitor's software may have loaded a profile of its own meanwhile.
                platform::refresh_gamma_ramp(&self.device)?;
                Ok(Some(Batch { settle_first: WHITE_SETTLE, ..native_batch(self.passthrough_wait()?) }))
            }
            Phase::Native => {
                let (&black, rest) = readings.split_first().ok_or("no readings")?;
                let mut ramps: [Vec<Reading>; 3] = Default::default();
                for (c, ramp) in ramps.iter_mut().enumerate() {
                    for (i, &level) in LEVELS.iter().enumerate() {
                        let xyz = *rest.get(c * LEVELS.len() + i).ok_or("missing readings")?;
                        ramp.push(Reading { code: f64::from(level) / 255.0, xyz });
                    }
                }
                let n = 3 * LEVELS.len();
                let less_black = |p: &Xyz| Xyz::new(p.x - black.x, p.y - black.y, p.z - black.z);
                self.bare_gray = rest.get(n).zip(rest.get(n + 1)).map(|(w, g)| (less_black(w), less_black(g)));
                let model = NativeModel::from_measurements(&NativeMeasurements { black, ramps })?;
                self.report.push_str(&model_report(&model, self.targets));
                let target = cal::target_matrix(&model, self.targets.white);
                let space = DeviceSpace::new(&model, self.targets.white).ok_or("the measured primaries are not independent")?;
                let profile = cal::calibrated_profile(&model, self.targets, &space, &GrayCorrection::none(), "colorprobe calibration (pass 1)".into());
                let name = self.first_name.clone();
                let wait = self.install_as_default(&name, &profile)?;
                self.model = Some(model);
                self.space = Some(space);
                self.target = Some(target);
                self.phase = Phase::Primaries;
                self.first_wait = Some(wait.clone());
                Ok(Some(applied_check_batch(wait)))
            }
            Phase::Primaries => {
                let [black, r, g, b, white, gray, grays @ ..] = readings else { return Err("missing readings".into()) };
                if grays.len() < REFINE_GRAYS.len() {
                    return Err("missing readings".into());
                }
                let col = |p: &Xyz| [p.x - black.x, p.y - black.y, p.z - black.z];
                let measured = Mat3::from_columns(col(r), col(g), col(b));
                let (Some(model), Some(space), Some(target)) = (&self.model, &self.space, &self.target) else {
                    return Err("calibration state lost".into());
                };
                if let Err(e) = check_profile_applied(model, space, self.targets.tone, Xyz::from_array(col(white)), Xyz::from_array(col(gray)), self.bare_gray, false) {
                    if self.applied_retried {
                        return Err(format!("{e}. {}", self.diagnosis()));
                    }
                    // Windows sometimes applies the correction only after the
                    // profile changes again: switch away and back, measure again.
                    self.applied_retried = true;
                    let _ = writeln!(self.report, "Windows wasn't applying pass 1 yet; asked it again.");
                    let mut wait = self.first_wait.clone().ok_or(e)?;
                    wait.nudged = false;
                    wait.nudge();
                    return Ok(Some(applied_check_batch(wait)));
                }
                let sum = Xyz::from_array(measured.apply([1.0; 3]));
                let (target, note) = balanced_target(model, target, sum, Xyz::from_array(col(white)));
                self.report.push_str(&note);
                // With ACM, Windows converted the sRGB patches to our space;
                // without it, they were the panel's own channels.
                let response = if self.unmanaged { measured } else { space.response_from_srgb(&measured) };
                let refined = space.refine(&response, &target).ok_or("measured primaries are not independent")?;
                let _ = writeln!(self.report, "Declared space after pass 1:\n{}\nRefined:\n{}", fmt_space(space), fmt_space(&refined));
                check_refinement(&space.declared, &refined.declared)?;
                let measured = |code: u8, xyz: &Xyz| Reading { code: f64::from(code) / 255.0, xyz: *xyz };
                let mut ramp: Vec<Reading> = REFINE_GRAYS.iter().zip(grays).map(|(&code, xyz)| measured(code, xyz)).collect();
                ramp.push(measured(CHECK_GRAY, gray));
                let gray = GrayCorrection::from_grays(model, self.targets.tone, *white, &ramp).ok_or("could not make sense of the grays")?;
                let levels = REFINE_GRAYS.iter().step_by(2).map(|&code| (code.to_string(), [f64::from(code) / 255.0; 3]));
                self.report.push_str(&gray_correction_report(&gray, levels));
                let profile = cal::calibrated_profile(model, self.targets, &refined, &gray, format!("colorprobe calibration {}", timestamp()));
                let name = self.final_name.clone();
                let wait = self.install_as_default(&name, &profile)?;
                self.phase = Phase::After;
                let mut patches = if self.unmanaged { app_managed_patches(&refined)? } else { srgb_patches() };
                patches.extend(SDR_CODES.iter().map(|&l| (format!("gray {l}"), PatchColor::Untagged8([l; 3]))));
                if self.unmanaged {
                    patches.extend(srgb_patches());
                }
                self.final_check = Some((wait.clone(), patches.clone()));
                Ok(Some(after_batch(patches, wait)))
            }
            Phase::After => {
                let n = accuracy::test_patches(TestSpace::Srgb8).len();
                if readings.len() < n + SDR_CODES.len() {
                    return Err("missing readings".into());
                }
                let after = accuracy::evaluate(TestSpace::Srgb8, &readings[..n], None);
                let grays: Vec<(f64, Xyz)> =
                    SDR_CODES.iter().zip(&readings[n..]).map(|(&l, &xyz)| (f64::from(l) / 255.0, xyz)).collect();
                if let Err(e) = self.check_final_applied(&grays) {
                    // Once: ask Windows again and measure the result again.
                    if let Some((mut wait, patches)) = self.final_check.take() {
                        let _ = writeln!(self.report, "Windows wasn't applying the final profile yet; asked it again.");
                        wait.nudged = false;
                        wait.nudge();
                        return Ok(Some(after_batch(patches, wait)));
                    }
                    let _ = writeln!(self.report, "\nWARNING: the results below may not be the calibration's. {e}.");
                }
                let raw = if self.unmanaged {
                    let raw = readings.get(n + SDR_CODES.len()..2 * n + SDR_CODES.len()).ok_or("missing readings")?;
                    Some(accuracy::evaluate(TestSpace::Srgb8, raw, None))
                } else {
                    None
                };
                self.tone = ToneCurve::sdr(self.targets.tone, &grays);
                self.finish(&after, raw.as_ref(), &grays);
                self.after = Some(after);
                Ok(None)
            }
            Phase::Done => Ok(None),
        }
    }

    /// Is Windows applying the final profile's curves? Judged like pass 1,
    /// from the readings of white and a mid gray: both have the same curves.
    fn check_final_applied(&self, grays: &[(f64, Xyz)]) -> Result<(), String> {
        let (Some(model), Some(space)) = (&self.model, &self.space) else { return Ok(()) };
        let at = |code: u8| {
            let (_, xyz) = grays.iter().find(|(v, _)| (v - f64::from(code) / 255.0).abs() < 1e-6)?;
            Some(Xyz::new(xyz.x - model.black.x, xyz.y - model.black.y, xyz.z - model.black.z))
        };
        let (Some(white), Some(gray)) = (at(255), at(CHECK_GRAY)) else { return Ok(()) };
        check_profile_applied(model, space, self.targets.tone, white, gray, self.bare_gray, true)
    }

    /// What Windows says about the display, for a failure report.
    fn diagnosis(&self) -> String {
        let list = match platform::uses_per_user_profiles(&self.device) {
            Some(true) => "your own profile list",
            Some(false) => "the system-wide profile list",
            None => "an unknown profile list",
        };
        let mhc2 = match platform::mhc2_capabilities(&self.device) {
            Some(c) if c.supported => "says it supports MHC2 calibration",
            Some(_) => "says it does NOT support MHC2 calibration in this mode",
            None => "didn't say whether it supports MHC2 calibration",
        };
        let dxgi = match DisplaySources::read(&self.device).dxgi_match {
            Some(DxgiSource::Mhc2Profile(p) | DxgiSource::ProfileMatrix(p) | DxgiSource::ProfileTableD50(p)) => {
                format!("Windows reports the colors of {}", p.file_name().map_or_else(|| p.display().to_string(), |n| n.to_string_lossy().into_owned()))
            }
            Some(DxgiSource::Edid) => "Windows reports the monitor's own (EDID) colors".into(),
            None => "Windows' reported colors match no profile".into(),
        };
        format!("For the record: the display uses {list}, its graphics driver {mhc2}, and {dxgi}")
    }

    /// Put the previous default profile back and remove what this run
    /// installed. Safe to call at any point, also more than once.
    pub fn abort(&mut self) {
        if self.phase == Phase::Done {
            return;
        }
        if !self.installed.is_empty()
            && let Some(p) = &self.previous
            && let Err(e) = platform::add_default_profile_for(&self.device, p, self.hdr)
        {
            let _ = writeln!(self.report, "Could not restore {p} as the default: {e}. Pick it in Settings → Display → Color profile.");
        }
        let any_installed = !self.installed.is_empty();
        for name in std::mem::take(&mut self.installed) {
            let _ = platform::remove_profile_for(&self.device, &name, self.hdr);
            let _ = platform::uninstall_profile(&name);
        }
        if any_installed && let Err(e) = platform::reload_active_profile(&self.device) {
            let _ = writeln!(
                self.report,
                "Could not make Windows reload the profile ({e}): if colors look wrong, switch Auto Color Management or HDR off and on in Settings → Display, or restart the PC."
            );
        }
        if any_installed
            && let Some(ramp) = &self.ramp_before
            && let Err(e) = platform::set_gamma_ramp(&self.device, ramp)
        {
            let _ = writeln!(self.report, "Could not put the previous graphics card curves back: {e}.");
        }
        self.phase = Phase::Done;
    }

    /// What the run found so far (complete once [`advance`] returns `None`).
    ///
    /// [`advance`]: Flow::advance
    pub fn report(&self) -> &str {
        &self.report
    }

    /// The final profile's file, kept in `./calibrations`.
    pub fn final_profile_path(&self) -> Option<PathBuf> {
        save_path(&self.final_name).ok()
    }

    /// Where to save the report of a run that was cancelled or failed.
    pub fn stopped_report_path(&self) -> Option<PathBuf> {
        self.final_profile_path().map(|p| p.with_extension("stopped.txt"))
    }

    /// sRGB accuracy measured through the new profile, once the run is done.
    pub fn accuracy_after(&self) -> Option<&SpaceResult> {
        self.after.as_ref()
    }

    /// The panel's own primaries, once measured.
    pub fn native_gamut(&self) -> Option<Triangle> {
        let [red, green, blue] = match (&self.model, &self.hdr_model) {
            (Some(m), _) => m.primaries.map(|p| p.xy()),
            (_, Some(m)) => m.primaries,
            _ => return None,
        };
        Some(Triangle { red: red?, green: green?, blue: blue? })
    }

    /// The tone curve measured through the new profile, once the run is done.
    pub fn tone_after(&self) -> Option<&ToneCurve> {
        self.tone.as_ref()
    }

    /// The state of white while the user adjusts it on the monitor; `None`
    /// outside that step.
    pub fn white_balance(&self) -> Option<&WhiteBalance> {
        self.white_now.as_ref().filter(|_| self.phase == Phase::WhiteAdjust)
    }

    /// In HDR, how the display's level compares with what is asked for, while
    /// the user adjusts it.
    pub fn hdr_level(&self) -> Option<HdrLevel> {
        self.hdr_level.filter(|_| self.phase == Phase::WhiteAdjust)
    }

    /// Is this a laptop's own screen? Those have no RGB sliders.
    pub fn built_in(&self) -> bool {
        self.built_in
    }

    /// What the control for the brightness of ordinary apps is called.
    pub fn brightness_slider(&self) -> &'static str {
        match (self.hdr, self.built_in) {
            (true, false) => "SDR content brightness",
            (_, true) => "the laptop's brightness slider",
            (false, false) => "brightness",
        }
    }

    /// What to adjust, in order, for the user.
    pub fn adjustment_steps(&self) -> &'static [&'static str] {
        match (self.hdr, self.built_in) {
            (true, true) => &[
                "The usual laptop brightness slider, until white has the brightness you want for ordinary apps. It \
                 changes HDR too, so set it first.",
                "The HDR content brightness slider, in Settings → System → Display → HDR, until the level below \
                 reads 100%. It works backwards from its name: further left makes HDR brighter.",
                "Check white's brightness once more. The profile corrects white's color.",
            ],
            (true, false) => &[
                "The monitor's own brightness, until HDR shows 100%. Often that is the maximum.",
                "Red, green and blue gain, if your monitor has them in HDR mode. If not, the profile corrects white.",
                "SDR content brightness, in Settings → System → Display → HDR: how bright ordinary apps are. You can \
                 also change this one after calibrating.",
            ],
            (false, true) => &["The usual laptop brightness slider. The profile corrects white's color."],
            (false, false) => &[
                "The red, green and blue gain sliders in the monitor's menu or its software. Make one small change, \
                 then wait for the readout to follow (a second or two).",
                "The monitor's brightness. Lowering a color dims white a little, so raise it if you need that back.",
            ],
        }
    }

    /// The user is done adjusting white: continue after the next reading.
    pub fn finish_white_adjustment(&mut self) {
        self.white_done = true;
    }

    fn judge_white(&mut self, white: Xyz) -> Result<WhiteBalance, String> {
        let primaries = self.white_primaries.as_ref().ok_or("calibration state lost")?;
        let balance = WhiteBalance::new(primaries, white, D65, self.steps.target_nits)
            .ok_or("the white and primary readings make no sense together: is the sensor on the patch?")?;
        self.white_now = Some(balance);
        Ok(balance)
    }

    fn report_white_adjustment(&mut self) {
        let _ = writeln!(self.report, "\n== White adjusted on the monitor ==");
        if let Some(n) = self.steps.target_nits {
            let _ = writeln!(self.report, "  brightness target {n:.0} cd/m²");
        }
        for (label, w) in [("before", self.white_start), ("after", self.white_now)] {
            if let Some(w) = w {
                let _ = writeln!(
                    self.report,
                    "  {label:<7} xy {}  Δu′v′ {:.4} from D65  {:.0} cd/m²",
                    fmt_xy(w.white.xy()),
                    w.delta_uv,
                    w.white.y
                );
            }
        }
        if let Some(HdrLevel(level)) = self.hdr_level {
            let _ = writeln!(
                self.report,
                "  HDR level {:.0}% of what is asked for; Windows' SDR white is now set to {:.0} cd/m²",
                level * 100.0,
                self.sdr_white
            );
        }
    }

    /// Install the pass-through profile and start measuring through it: the
    /// white adjustment if wanted, else the panel's channels.
    fn begin_bare_panel(&mut self) -> Result<Batch, String> {
        if self.hdr {
            return self.begin_hdr_native();
        }
        let name = self.pass_name.clone();
        let wait = self.install_as_default(&name, &cal::passthrough_profile())?;
        if self.steps.adjust_white {
            self.phase = Phase::WhiteStart;
            return Ok(white_start_batch(wait));
        }
        self.phase = Phase::Native;
        Ok(native_batch(wait))
    }

    /// Whether the profile that was the default before the run corrects the
    /// display (an MHC2 profile), so measuring through it by mistake would
    /// matter.
    fn previous_corrects(&self) -> bool {
        self.previous
            .as_ref()
            .and_then(|name| IccProfile::load(&platform::color_directory().join(name)).ok())
            .is_some_and(|p| p.mhc2.is_some())
    }

    /// Wait for the already installed pass-through profile (again).
    fn passthrough_wait(&self) -> Result<ProfileWait, String> {
        let red = cal::passthrough_profile().red.xy().ok_or("the pass-through profile has no red primary")?;
        Ok(ProfileWait {
            device: self.device.clone(),
            name: self.pass_name.clone(),
            red: (!self.unmanaged || self.dxgi_tracked).then_some(red),
            hdr: self.hdr,
            nudged: false,
        })
    }

    /// Without ACM, `after` is what color-managed apps show and `raw` what
    /// the other apps show.
    fn finish(&mut self, after: &SpaceResult, raw: Option<&SpaceResult>, grays: &[(f64, Xyz)]) {
        let _ = writeln!(self.report, "\n== Calibrated: {} ==", self.final_name);
        if let Some(b) = &self.baseline {
            self.report.push_str(&space_report(if raw.is_some() { "Before, in apps without color management" } else { "Before" }, b));
        }
        self.report.push_str(&space_report(if raw.is_some() { "After, in color-managed apps" } else { "After" }, after));
        if let Some(raw) = raw {
            self.report.push_str(&space_report("After, in apps without color management", raw));
        }
        self.report.push_str(&gray_report(grays, self.targets));
        self.report_gray_tint();
        let average = |r: &SpaceResult| accuracy::averages(r).0;
        match (&self.baseline, raw) {
            (Some(b), None) => {
                let _ = writeln!(self.report, "Average sRGB ΔE00: before {:.2}, after {:.2}", average(b), average(after));
            }
            (before, Some(raw)) => {
                let before = before.as_ref().map_or(String::new(), |b| format!("before {:.2}, ", average(b)));
                let _ = writeln!(
                    self.report,
                    "Average sRGB ΔE00 in apps without color management: {before}after {:.2}\n\
                     Average sRGB ΔE00 in color-managed apps: after {:.2}",
                    average(raw),
                    average(after)
                );
            }
            (None, None) => {}
        }
        let _ = writeln!(
            self.report,
            "\nThe new profile is the default for {}. Your previous default ({}) is still associated: \
             pick it in Settings → Display → Color profile to switch back.",
            self.display_name,
            self.previous.as_deref().unwrap_or("none")
        );
        self.phase = Phase::Done;
    }

    fn report_gray_tint(&mut self) {
        if let Some(tint) = self.tone.as_ref().and_then(GrayTint::new) {
            let _ = writeln!(self.report, "Gray tint: {}", tint.summarize().text);
        }
    }

    /// Remove everything this run installed except the final profile.
    fn remove_temporary_profiles(&mut self) {
        for name in self.installed.iter().filter(|n| **n != self.final_name) {
            let _ = platform::remove_profile_for(&self.device, name, self.hdr);
            let _ = platform::uninstall_profile(name);
        }
        self.installed.retain(|n| *n == self.final_name);
    }

    /// Write `profile` to a file, install it, and make it the display's
    /// default. Returns what to wait for before measuring with it.
    fn install_as_default(&mut self, name: &str, profile: &DisplayProfile) -> Result<ProfileWait, String> {
        // Without ACM, DXGI follows the profile on some displays only; check
        // before changing anything whether it follows the current one.
        if self.unmanaged {
            self.dxgi_tracked = matches!(
                DisplaySources::read(&self.device).dxgi_match,
                Some(DxgiSource::Mhc2Profile(_) | DxgiSource::ProfileMatrix(_))
            );
        }
        let path = save_path(name).map_err(|e| e.to_string())?;
        let bytes = profile.to_bytes();
        std::fs::write(&path, &bytes).map_err(|e| format!("writing {}: {e}", path.display()))?;
        platform::install_profile(&path)?;
        self.installed.push(name.to_owned());
        platform::add_default_profile_for(&self.device, name, self.hdr)?;
        if name == self.final_name {
            // Removing profiles can make Windows reload the display, so do it
            // before measuring the result, not after.
            self.remove_temporary_profiles();
        }
        platform::reload_active_profile(&self.device)?;
        // As Windows reads it from the file, which can differ slightly from what we asked for.
        let red = IccProfile::parse(&bytes).map_err(|e| e.to_string())?.red.ok_or("the profile's red primary has no chromaticity")?;
        Ok(ProfileWait { device: self.device.clone(), name: name.to_owned(), red: (!self.unmanaged || self.dxgi_tracked).then_some(red), hdr: self.hdr, nudged: false })
    }
}

// ----- HDR ----------------------------------------------------------------------

impl Flow {
    /// An scRGB patch for absolute linear BT.709 light (cd/m²). The patch
    /// window treats scRGB 1.0 as SDR white.
    fn nits(&self, rgb: [f64; 3]) -> PatchColor {
        PatchColor::ScRgb(rgb.map(|v| v / self.sdr_white))
    }

    fn ladder_patches(&self) -> Vec<(String, PatchColor)> {
        hdr::LADDER.iter().map(|&n| (format!("gray {n} cd/m²"), self.nits([n; 3]))).collect()
    }

    fn reference_patches(&self) -> Vec<(String, PatchColor)> {
        ["sRGB red", "sRGB green", "sRGB blue"]
            .iter()
            .zip(hdr::srgb_inputs())
            .map(|(name, c)| (format!("{name} ({:.0} cd/m² white)", hdr::REFERENCE_WHITE), self.nits(c)))
            .collect()
    }

    /// Measure what Windows does with the pass 1 profile: black, the
    /// reference colors, white and the grays to correct.
    fn hdr_check_patches(&self, model: &HdrModel) -> Vec<(String, PatchColor)> {
        let mut patches = vec![("black".to_owned(), self.nits([0.0; 3]))];
        patches.extend(self.reference_patches());
        let w = hdr::REFERENCE_WHITE;
        patches.push((format!("white ({w:.0} cd/m²)"), self.nits([w; 3])));
        patches.extend(model.tracked_levels().map(|n| (format!("gray {n} cd/m²"), self.nits([n; 3]))));
        patches
    }

    fn begin_hdr_native(&mut self) -> Result<Batch, String> {
        let d = self.dxgi.as_ref();
        let pass = hdr::hdr_profile(
            "colorprobe HDR pass-through (temporary)".into(),
            [d.map(|d| d.red), d.map(|d| d.green), d.map(|d| d.blue)],
            d.map_or(0.0, |d| d.min_nits),
            d.map_or(1000.0, |d| d.max_nits).max(100.0),
            &Mat3::IDENTITY,
            hdr::identity_luts(),
            "'Purpose':'pass-through for measuring the bare panel'",
        );
        let name = self.pass_name.clone();
        self.install_as_default(&name, &pass)?;
        if !self.steps.adjust_white {
            self.phase = Phase::Native;
            return Ok(self.hdr_native_batch());
        }
        self.phase = Phase::WhiteStart;
        let mut patches = self.wide_patches();
        patches.extend(self.hdr_adjust_patches());
        Ok(Batch {
            title: "Adjust white and brightness: measuring the starting point",
            patches,
            settle_first: PROFILE_SETTLE,
            wait_for: None,
        })
    }

    /// The BT.2020 primaries, which the display clips to its own.
    fn wide_patches(&self) -> Vec<(String, PatchColor)> {
        ["BT.2020 red", "BT.2020 green", "BT.2020 blue"]
            .iter()
            .zip(hdr::wide_inputs())
            .map(|(name, c)| ((*name).to_owned(), self.nits(c)))
            .collect()
    }

    /// A gray of known absolute luminance, for the display's HDR level, and
    /// the white of ordinary apps.
    fn hdr_adjust_patches(&self) -> Vec<(String, PatchColor)> {
        let w = hdr::REFERENCE_WHITE;
        vec![
            (format!("HDR gray {w:.0} cd/m²"), self.nits([w; 3])),
            ("SDR white".to_owned(), PatchColor::Untagged8([255; 3])),
        ]
    }

    /// Take in one reading of each of [`Flow::hdr_adjust_patches`].
    fn judge_hdr_white(&mut self, gray: Xyz, white: Xyz) -> Result<WhiteBalance, String> {
        self.hdr_level = Some(HdrLevel(gray.y / hdr::REFERENCE_WHITE));
        // The user may have moved SDR content brightness, which absolute
        // patches are relative to.
        if let Some(nits) = platform::display_named(&self.device).and_then(|d| d.sdr_white_nits).filter(|n| *n > 0.0) {
            self.sdr_white = nits;
        }
        self.judge_white(white)
    }

    fn hdr_adjust_batch(&self) -> Batch {
        Batch {
            title: "Adjust white and brightness on the display",
            patches: self.hdr_adjust_patches(),
            // The previous reading was SDR white, often several times
            // brighter: let the screen and its backlight dim to the gray.
            settle_first: HDR_GRAY_SETTLE,
            wait_for: None,
        }
    }

    fn hdr_native_batch(&self) -> Batch {
        let mut patches = vec![("black".to_owned(), self.nits([0.0; 3]))];
        patches.extend(self.ladder_patches());
        patches.extend(self.reference_patches());
        patches.extend(self.wide_patches());
        Batch { title: "Measuring the bare panel (HDR)", patches, settle_first: PROFILE_SETTLE, wait_for: None }
    }

    fn advance_hdr(&mut self, readings: &[Xyz]) -> Result<Option<Batch>, String> {
        let n_ladder = hdr::LADDER.len();
        match self.phase {
            Phase::Baseline => {
                self.baseline = Some(accuracy::evaluate(TestSpace::Srgb8, readings, None));
                self.begin_hdr_native().map(Some)
            }
            Phase::Native => {
                if readings.len() < 1 + n_ladder + 6 {
                    return Err("missing readings".into());
                }
                let black = readings[0];
                let grays = hdr::LADDER.iter().copied().zip(readings[1..=n_ladder].iter().copied()).collect();
                let rest = &readings[1 + n_ladder..];
                let m = HdrMeasurements { black, grays, srgb: [rest[0], rest[1], rest[2]], wide: [rest[3], rest[4], rest[5]] };
                self.hdr_bare = Some(m.srgb);
                let model = HdrModel::from_measurements(&m)?;
                self.report.push_str(&hdr_model_report(&model));
                let first = model.initial_matrix().ok_or("the measured colors are not independent")?;
                let profile = self.hdr_calibrated(&model, &first, &GrayCorrection::none(), "colorprobe HDR calibration (pass 1)".into());
                let name = self.first_name.clone();
                self.install_as_default(&name, &profile)?;
                let patches = self.hdr_check_patches(&model);
                self.hdr_model = Some(model);
                self.first = Some(first);
                self.phase = Phase::Primaries;
                Ok(Some(Batch { title: "Checking how Windows applies it, and the grays", patches, settle_first: PROFILE_SETTLE, wait_for: None }))
            }
            Phase::Primaries => {
                let [black, r, g, b, white, grays @ ..] = readings else { return Err("missing readings".into()) };
                let black = hdr::physical_black(*black);
                let col = |p: &Xyz| [p.x - black.x, p.y - black.y, p.z - black.z];
                let measured = Mat3::from_columns(col(r), col(g), col(b));
                let (Some(model), Some(first)) = (self.hdr_model.clone(), self.first) else {
                    return Err("calibration state lost".into());
                };
                let (model, first) = (&model, &first);
                // White should be close to red + green + blue in brightness;
                // if not, one reading caught a transient (the panel settling
                // after the profile change). Measure the batch once more.
                let sum_y = col(r)[1] + col(g)[1] + col(b)[1];
                let white_y = col(white)[1];
                if white_y <= 0.0 || (sum_y / white_y - 1.0).abs() > 0.05 {
                    if !self.hdr_remeasured {
                        self.hdr_remeasured = true;
                        let _ = writeln!(
                            self.report,
                            "Red + green + blue ({sum_y:.1} cd/m²) didn't add up to white ({white_y:.1} cd/m²): measuring again"
                        );
                        let patches = self.hdr_check_patches(model);
                        return Ok(Some(Batch { title: "Measuring the colors again", patches, settle_first: PROFILE_SETTLE, wait_for: None }));
                    }
                    return Err(format!(
                        "the readings are inconsistent twice in a row: red + green + blue = {sum_y:.1} cd/m², white = {white_y:.1} cd/m². Check that the colorimeter sits flat on the screen and nothing else changes the picture"
                    ));
                }
                if let Some(bare) = &self.hdr_bare {
                    check_hdr_profile_applied(first, bare, &[*r, *g, *b])?;
                }
                let refined = hdr::refine_matrix(first, &measured, model.scale).ok_or("measured colors are not independent")?;
                let _ = writeln!(self.report, "Matrix after pass 1:\n{}\nRefined:\n{}", fmt_mat(first), fmt_mat(&refined));
                check_refinement(first, &refined)?;
                let refined = self.balance_white(model, &refined, [col(r), col(g), col(b)], col(white));
                let grays: Vec<(f64, Xyz)> = model.tracked_levels().zip(grays.iter().copied()).collect();
                if grays.len() < model.tracked_levels().count() {
                    return Err("missing readings".into());
                }
                let gray = model.gray_correction(first, *white, &grays).ok_or("could not make sense of the grays")?;
                let levels = grays.iter().map(|&(n, _)| (format!("{n} cd/m²"), HdrModel::gray_codes(first, n)));
                self.report.push_str(&gray_correction_report(&gray, levels));
                let profile = self.hdr_calibrated(model, &refined, &gray, format!("colorprobe HDR calibration {}", timestamp()));
                let name = self.final_name.clone();
                self.install_as_default(&name, &profile)?;
                self.phase = Phase::After;
                let mut patches = srgb_patches();
                patches.extend(self.ladder_patches());
                patches.extend(self.reference_patches());
                Ok(Some(Batch {
                    title: "After: SDR content, gray ladder and colors",
                    patches,
                    settle_first: PROFILE_SETTLE,
                    wait_for: None,
                }))
            }
            Phase::After => {
                let n = accuracy::test_patches(TestSpace::Srgb8).len();
                if readings.len() < n + n_ladder + 3 {
                    return Err("missing readings".into());
                }
                let after = accuracy::evaluate(TestSpace::Srgb8, &readings[..n], None);
                let grays: Vec<(f64, Xyz)> = hdr::LADDER.iter().copied().zip(readings[n..n + n_ladder].iter().copied()).collect();
                let colors = &readings[n + n_ladder..n + n_ladder + 3];
                self.tone = Some(ToneCurve::hdr(&grays));
                self.finish_hdr(&after, &grays, colors);
                self.after = Some(after);
                Ok(None)
            }
            Phase::WhiteStart => {
                let [r, g, b, gray, white] = readings else { return Err("expected 5 readings".into()) };
                self.white_primaries = Some([*r, *g, *b]);
                self.white_start = Some(self.judge_hdr_white(*gray, *white)?);
                self.phase = Phase::WhiteAdjust;
                Ok(Some(self.hdr_adjust_batch()))
            }
            Phase::WhiteAdjust => {
                let &[gray, white] = readings else { return Err("expected 2 readings".into()) };
                self.judge_hdr_white(gray, white)?;
                if !self.white_done {
                    return Ok(Some(self.hdr_adjust_batch()));
                }
                self.report_white_adjustment();
                self.phase = Phase::Native;
                platform::refresh_gamma_ramp(&self.device)?;
                Ok(Some(self.hdr_native_batch()))
            }
            Phase::Done => Ok(None),
        }
    }

    /// Correct white for the panel's deviation from simple addition: with
    /// the pass 1 matrix, `white` should have equalled red + green + blue.
    /// Big gains mean something else went wrong, so they are reported and
    /// not applied.
    fn balance_white(&mut self, model: &HdrModel, matrix: &Mat3, primaries: [[f64; 3]; 3], white: [f64; 3]) -> Mat3 {
        let predicted: [f64; 3] = std::array::from_fn(|i| primaries.iter().map(|p| p[i]).sum());
        let xy = |v: [f64; 3]| Xyz::from_array(v).xy().unwrap_or(Xy { x: 0.0, y: 0.0 });
        let (p, m) = (xy(predicted), xy(white));
        let _ = write!(
            self.report,
            "White at {:.0} cd/m²: red + green + blue give {:.4},{:.4}, white measured {:.4},{:.4}",
            hdr::REFERENCE_WHITE, p.x, p.y, m.x, m.y
        );
        match hdr::white_correction(&model.response, predicted, white) {
            Some((c, gains)) if gains.iter().all(|g| (0.9..=1.1).contains(g)) => {
                let _ = writeln!(self.report, "; channel gains {:.3} {:.3} {:.3}", gains[0], gains[1], gains[2]);
                c * *matrix
            }
            Some((_, gains)) => {
                let _ = writeln!(
                    self.report,
                    "; gains {:.3} {:.3} {:.3} are implausible, white left uncorrected",
                    gains[0], gains[1], gains[2]
                );
                *matrix
            }
            None => {
                let _ = writeln!(self.report, "; could not balance white");
                *matrix
            }
        }
    }

    fn hdr_calibrated(&self, model: &HdrModel, matrix: &Mat3, gray: &GrayCorrection, description: String) -> DisplayProfile {
        hdr::hdr_profile(
            description,
            model.primaries,
            model.black.y,
            model.peak,
            matrix,
            model.lookup_tables(gray, cal::LUT_SIZE),
            &format!("'Scale':'{:.3}','TracksTo':'{:.0}'", model.scale, model.track_max),
        )
    }

    fn finish_hdr(&mut self, after: &SpaceResult, grays: &[(f64, Xyz)], colors: &[Xyz]) {
        let scale = self.hdr_model.as_ref().map_or(1.0, |m| m.scale);
        let black = self.hdr_model.as_ref().map_or(Xyz::default(), |m| m.black);
        let _ = writeln!(self.report, "\n== Calibrated: {} ==", self.final_name);
        let _ = writeln!(self.report, "== Gray ladder (target: requested × {scale:.3}, D65) ==");
        let _ = writeln!(self.report, "  {:>9} {:>10} {:>10} {:>9} {:>15} {:>8}", "requested", "target", "measured", "% target", "xy", "Δu′v′");
        for &(n, xyz) in grays {
            let y = xyz.y - black.y;
            let duv = xyz.uv().map_or(f64::NAN, |uv| uv.distance(D65.to_uv()));
            let _ = writeln!(
                self.report,
                "  {:>9.1} {:>10.2} {:>10.2} {:>9.1} {:>15} {:>8.4}",
                n,
                n * scale,
                y,
                y / (n * scale) * 100.0,
                fmt_xy(xyz.xy()),
                duv
            );
        }
        self.report_gray_tint();
        let _ = writeln!(self.report, "== Colors at {:.0} cd/m² white (scRGB) ==", hdr::REFERENCE_WHITE);
        let targets = [Xy::new(0.64, 0.33), Xy::new(0.30, 0.60), Xy::new(0.15, 0.06)];
        let target_y = [0.2126, 0.7152, 0.0722];
        for (i, name) in ["red", "green", "blue"].iter().enumerate() {
            let Some(c) = colors.get(i) else { continue };
            let y = c.y - black.y;
            let want = target_y[i] * hdr::REFERENCE_WHITE * scale;
            let _ = writeln!(
                self.report,
                "  sRGB {name:<6} target {:.4},{:.4}  measured {}  {:.1} cd/m² ({:.0}% of target)",
                targets[i].x,
                targets[i].y,
                fmt_xy(c.xy()),
                y,
                y / want * 100.0
            );
        }
        let _ = writeln!(self.report, "\nSDR content in HDR (8-bit sRGB, shown at SDR white):");
        if let Some(b) = &self.baseline {
            self.report.push_str(&space_report("Before", b));
        }
        self.report.push_str(&space_report("After", after));
        if let Some(b) = &self.baseline {
            let (wb, wa) = (accuracy::averages(b), accuracy::averages(after));
            let _ = writeln!(self.report, "Average sRGB ΔE00: before {:.2}, after {:.2}", wb.0, wa.0);
        }
        let _ = writeln!(
            self.report,
            "\nThe new profile is the HDR default for {}. Your previous HDR default ({}) is still associated: \
             pick it in Settings → Display → Color profile (with HDR on) to switch back.",
            self.display_name,
            self.previous.as_deref().unwrap_or("none")
        );
        self.phase = Phase::Done;
    }
}

/// Windows may accept an HDR profile as the default yet not apply it (seen
/// on a laptop panel, where even Windows' own HDR Calibration profile had no
/// effect). If the pass 1 matrix should visibly change the colors and the
/// readings didn't move, stop instead of building on nothing.
fn check_hdr_profile_applied(first: &Mat3, bare: &[Xyz; 3], now: &[Xyz; 3]) -> Result<(), String> {
    let expected = (0..3)
        .flat_map(|i| (0..3).map(move |j| (i, j)))
        .map(|(i, j)| (first.0[i][j] - if i == j { 1.0 } else { 0.0 }).abs())
        .fold(0.0, f64::max);
    let moved = bare
        .iter()
        .zip(now)
        .map(|(a, b)| {
            let dy = ((b.y - a.y) / a.y.max(1e-6)).abs();
            let dxy = match (a.xy(), b.xy()) {
                (Some(p), Some(q)) => ((p.x - q.x).powi(2) + (p.y - q.y).powi(2)).sqrt() * 10.0,
                _ => 0.0,
            };
            dy.max(dxy)
        })
        .fold(0.0, f64::max);
    if expected > 0.02 && moved < expected / 5.0 {
        return Err(format!(
            "Windows made the profile the HDR default but isn't applying it: the colors moved {:.1}% where the pass 1 profile should have moved them about {:.0}%. Some displays and drivers ignore MHC2 profiles in HDR",
            moved * 100.0,
            expected * 100.0
        ));
    }
    Ok(())
}

fn hdr_model_report(model: &HdrModel) -> String {
    let mut s = String::from("\n== Bare panel (HDR) ==\n");
    let _ = writeln!(s, "  black  {:8.4} cd/m²  xy {}", model.black.y, fmt_xy(model.black.xy()));
    for (name, p) in ["red", "green", "blue"].iter().zip(model.primaries) {
        let _ = writeln!(s, "  {name:<6} primary xy {}", fmt_xy(p));
    }
    let _ = writeln!(s, "  peak   {:8.1} cd/m² (full patch)", model.peak);
    let _ = writeln!(
        s,
        "  level  {:.3} × requested over 25–203 cd/m² (brightness slider and panel), tracks PQ within 10% up to {:.0} cd/m²",
        model.scale, model.track_max
    );
    let _ = writeln!(s, "  {:>9} {:>10}", "requested", "measured/requested");
    for &(n, r) in &model.tracking {
        let _ = writeln!(s, "  {:>9.1} {:>10.3}", n, r);
    }
    s
}

/// "gamma 2.2, D65 white" and the like.
pub fn describe(targets: Targets) -> String {
    let tone = match targets.tone {
        crate::color::rgb_space::TransferFunction::Srgb => "the piecewise sRGB curve".to_owned(),
        crate::color::rgb_space::TransferFunction::Gamma(g) => format!("gamma {g}"),
        other => format!("{other:?}"),
    };
    let white = match targets.white {
        WhiteTarget::D65 => "D65 white",
        WhiteTarget::Native => "the panel's native white",
    };
    format!("{tone}, {white}")
}

/// White once more, for the live readout.
fn white_batch() -> Batch {
    Batch {
        title: "Adjust white on the monitor",
        patches: vec![("white".to_owned(), PatchColor::Untagged8([255; 3]))],
        settle_first: Duration::ZERO,
        wait_for: None,
    }
}

/// Every channel of the bare panel, through the pass-through profile.
fn native_batch(wait: ProfileWait) -> Batch {
    let mut patches = vec![("black".to_owned(), PatchColor::Untagged8([0, 0, 0]))];
    for (c, channel) in ["red", "green", "blue"].iter().enumerate() {
        for &level in &LEVELS {
            let mut rgb = [0u8; 3];
            rgb[c] = level;
            patches.push((format!("{channel} {level}"), PatchColor::Untagged8(rgb)));
        }
    }
    patches.push(("white".to_owned(), PatchColor::Untagged8([255; 3])));
    patches.push((format!("gray {CHECK_GRAY}"), PatchColor::Untagged8([CHECK_GRAY; 3])));
    Batch { title: "Measuring the bare panel", patches, settle_first: PROFILE_SETTLE, wait_for: Some(wait) }
}

fn srgb_patches() -> Vec<(String, PatchColor)> {
    accuracy::test_patches(TestSpace::Srgb8).into_iter().map(|p| (p.name.to_owned(), p.color)).collect()
}

/// The sRGB test patches as a color-managed app would send them to a display
/// without ACM: converted with the profile.
fn app_managed_patches(space: &DeviceSpace) -> Result<Vec<(String, PatchColor)>, String> {
    srgb_patches()
        .into_iter()
        .map(|(name, color)| {
            let PatchColor::Untagged8(rgb) = color else { return Ok((name, color)) };
            let sent = space.app_values(rgb.map(|v| f64::from(v) / 255.0)).ok_or("the declared primaries are not independent")?;
            Ok((format!("{name}, color-managed"), PatchColor::Untagged8(sent)))
        })
        .collect()
}

/// Where profile files are written before installing (a copy stays there).
/// [`cal::balance_target`], unless its gains are too large to be the panel's
/// own unevenness. Also returns a line for the report.
fn balanced_target(model: &NativeModel, target: &Mat3, sum: Xyz, white: Xyz) -> (Mat3, String) {
    let readings = format!("
White: red + green + blue give {}, white measured {}", fmt_xy(sum.xy()), fmt_xy(white.xy()));
    match cal::balance_target(model, target, sum, white) {
        Some((balanced, [r, g, b])) if [r, g, b].iter().all(|g| (0.95..=1.05).contains(g)) => {
            (balanced, format!("{readings}; channel gains {r:.3} {g:.3} {b:.3}
"))
        }
        Some((_, [r, g, b])) => {
            (*target, format!("{readings}; gains {r:.3} {g:.3} {b:.3} are implausible, white left uncorrected
"))
        }
        None => (*target, format!("{readings}; could not balance white
")),
    }
}

fn save_path(name: &str) -> std::io::Result<PathBuf> {
    let dir = std::env::current_dir()?.join("calibrations");
    std::fs::create_dir_all(&dir)?;
    Ok(dir.join(name))
}

fn fmt_xy(xy: Option<Xy>) -> String {
    xy.map_or("—".into(), |xy| format!("{:.4},{:.4}", xy.x, xy.y))
}

fn model_report(model: &NativeModel, targets: Targets) -> String {
    let mut s = String::from("\n== Bare panel ==\n");
    let white = model.white();
    let _ = writeln!(s, "  black  {:8.3} cd/m²  xy {}", model.black.y, fmt_xy(model.black.xy()));
    for (name, p) in ["red", "green", "blue"].iter().zip(model.primaries) {
        let _ = writeln!(s, "  {name:<6} {:8.3} cd/m²  xy {}", p.y, fmt_xy(p.xy()));
    }
    let _ = writeln!(s, "  white  {:8.3} cd/m²  xy {}", white.y, fmt_xy(white.xy()));
    for (name, curve) in ["red", "green", "blue"].iter().zip(&model.curves) {
        let gammas: Vec<String> =
            [0.25, 0.5, 0.75].iter().map(|&v| format!("{:.2}", curve.light(v).ln() / f64::ln(v))).collect();
        let _ = writeln!(s, "  {name:<6} effective gamma at 25/50/75%: {}", gammas.join(" / "));
    }
    let target = Xyz::from_array(cal::target_matrix(model, targets.white).apply([1.0; 3]));
    let _ = writeln!(s, "  calibrated white: {:.1} cd/m² at xy {}", target.y, fmt_xy(target.xy()));
    s
}

fn space_report(when: &str, r: &SpaceResult) -> String {
    let mut s = format!("== {when}: {} ==\n", r.space.name());
    let _ = writeln!(s, "  {:<12} {:>15} {:>15} {:>16} {:>7}", "patch", "target xy", "measured xy", "Y % (target)", "ΔE00");
    for p in &r.patches {
        let _ = writeln!(
            s,
            "  {:<12} {:>15} {:>15} {:>7.1} ({:>5.1}) {:>7.2}{}",
            p.patch.name,
            fmt_xy(p.target_xy),
            fmt_xy(p.measured_xy),
            p.measured_y * 100.0,
            p.target_y * 100.0,
            p.delta_e,
            if p.reproducible { "" } else { "  beyond panel" }
        );
    }
    s
}

fn gray_report(grays: &[(f64, Xyz)], targets: Targets) -> String {
    let mut s = String::from("== Gray ramp ==\n");
    let Some(&(_, white)) = grays.last() else { return s };
    let want_white = match targets.white {
        WhiteTarget::D65 => D65,
        WhiteTarget::Native => white.xy().unwrap_or(D65),
    };
    let _ = writeln!(s, "  {:<6} {:>9} {:>10} {:>10} {:>15} {:>8}", "level", "cd/m²", "% white", "% target", "xy", "Δu′v′");
    for &(v, xyz) in grays {
        let target = targets.tone.decode(v) * 100.0;
        let duv = xyz.uv().map_or(f64::NAN, |uv| uv.distance(want_white.to_uv()));
        let _ = writeln!(
            s,
            "  {:<6.0} {:>9.3} {:>10.2} {:>10.2} {:>15} {:>8.4}",
            v * 255.0,
            xyz.y,
            xyz.y / white.y * 100.0,
            target,
            fmt_xy(xyz.xy()),
            duv
        );
    }
    s
}

/// Measure the result: sRGB accuracy and the gray ramp.
fn after_batch(patches: Vec<(String, PatchColor)>, wait: ProfileWait) -> Batch {
    Batch {
        title: "After: sRGB accuracy and gray ramp",
        patches,
        settle_first: PROFILE_SETTLE,
        wait_for: Some(wait),
    }
}

/// The white adjustment's starting point: the three channels and white.
fn white_start_batch(wait: ProfileWait) -> Batch {
    let full = |label: &str, rgb| (label.to_owned(), PatchColor::Untagged8(rgb));
    Batch {
        title: "Adjust white: measuring the starting point",
        patches: vec![
            full("red", [255, 0, 0]),
            full("green", [0, 255, 0]),
            full("blue", [0, 0, 255]),
            full("white", [255; 3]),
        ],
        settle_first: PROFILE_SETTLE,
        wait_for: Some(wait),
    }
}

/// What the gray correction does at some levels: their names, and the signal
/// each channel gets there.
fn gray_correction_report(gray: &GrayCorrection, levels: impl Iterator<Item = (String, [f64; 3])>) -> String {
    let mut s = String::from("Gray correction (each channel's light, changed by):\n");
    let _ = writeln!(s, "  {:<12} {:>7} {:>7} {:>7}", "level", "red", "green", "blue");
    for (level, codes) in levels {
        let [r, g, b] = std::array::from_fn(|c| (gray.factor(c, codes[c]) - 1.0) * 100.0);
        let _ = writeln!(s, "  {level:<12} {r:>+6.1}% {g:>+6.1}% {b:>+6.1}%");
    }
    s
}

/// Measure what Windows does with the pass 1 profile: black, the three
/// channels, white, a mid gray and the grays to correct.
fn applied_check_batch(wait: ProfileWait) -> Batch {
    let mut patches = vec![("black".to_owned(), PatchColor::Untagged8([0, 0, 0]))];
    for (c, name) in ["red", "green", "blue"].iter().enumerate() {
        let mut rgb = [0u8; 3];
        rgb[c] = 255;
        patches.push(((*name).to_owned(), PatchColor::Untagged8(rgb)));
    }
    patches.push(("white".to_owned(), PatchColor::Untagged8([255; 3])));
    for code in std::iter::once(CHECK_GRAY).chain(REFINE_GRAYS) {
        patches.push((format!("gray {code}"), PatchColor::Untagged8([code; 3])));
    }
    Batch {
        title: "Checking how Windows applies it, and the grays",
        patches,
        settle_first: PROFILE_SETTLE,
        wait_for: Some(wait),
    }
}

/// Windows may make a profile the default yet not apply its curves. If white
/// and a mid gray (black subtracted) look like the bare panel rather than the
/// calibrated one, stop: refining from that would build on nothing.
///
/// With `bare_measured` (white and gray as measured on the bare panel), gray is
/// judged as a share of white, so drift in brightness doesn't matter, and
/// against the measured bare gray rather than the one the channels predict.
/// Pass 1 was made from the channels, so it should change gray by the
/// factor they predict; the `refined` profile corrects gray itself, so it
/// should reach the target.
fn check_profile_applied(
    model: &NativeModel,
    space: &DeviceSpace,
    tone: TransferFunction,
    white: Xyz,
    gray: Xyz,
    bare_measured: Option<(Xyz, Xyz)>,
    refined: bool,
) -> Result<(), String> {
    /// A smaller change than this can't be told from measurement noise.
    const VISIBLE: f64 = 0.03;
    let code = f64::from(CHECK_GRAY) / 255.0;
    let light = |shares: [f64; 3]| Xyz::from_array(model.matrix().apply(shares));
    let calibrated = [light(space.gains), light(space.gains.map(|g| g * tone.decode(code)))];
    let bare = [light([1.0; 3]), light(std::array::from_fn(|c| model.curves[c].light(code)))];
    let apart = |a: &[Xyz; 2], b: &[Xyz; 2]| {
        a.iter()
            .zip(b)
            .flat_map(|(a, b)| a.to_array().into_iter().zip(b.to_array()).map(|(x, y)| (x - y).abs() / b.y))
            .fold(0.0, f64::max)
    };
    let measured = [white, gray];
    // White's color tells the two apart most reliably: brightness also
    // drifts as the panel warms up. Use it when the correction moves white
    // visibly; otherwise compare white and gray as a whole.
    const VISIBLE_UV: f64 = 0.002;
    let uv_apart = |a: Xyz, b: Xyz| a.uv().zip(b.uv()).map(|(a, b)| a.distance(b));
    let share = |w: Xyz, g: Xyz| if w.y > 0.0 { g.y / w.y } else { 0.0 };
    let mut shares = String::new();
    let tone_looks_bare = match bare_measured {
        Some((bare_white, bare_gray)) => {
            let bare_share = share(bare_white, bare_gray);
            let predicted = share(calibrated[0], calibrated[1]);
            let expected = if refined { predicted } else { bare_share * predicted / share(bare[0], bare[1]) };
            let now = share(white, gray);
            shares = format!(" As a share of white, gray 128 measured {now:.3}; on the bare panel {bare_share:.3}; expected {expected:.3}.");
            ((expected - bare_share).abs() > VISIBLE * bare_share).then(|| (now - bare_share).abs() < (now - expected).abs())
        }
        None => (apart(&calibrated, &bare) > VISIBLE).then(|| apart(&measured, &bare) < apart(&measured, &calibrated)),
    };
    let looks_bare = match (uv_apart(calibrated[0], bare[0]), uv_apart(white, bare[0]), uv_apart(white, calibrated[0])) {
        (Some(shift), Some(to_bare), Some(to_calibrated)) if shift > VISIBLE_UV => to_bare < to_calibrated,
        _ => tone_looks_bare.unwrap_or(false),
    };
    if looks_bare {
        let show = |xyz: Xyz| xyz.xy().map_or_else(|| "?".into(), |p| format!("{:.4}, {:.4} at {:.1} cd/m²", p.x, p.y, xyz.y));
        return Err(format!(
            "Windows made the new profile the default but isn't applying its correction: white and gray \
             still look like the uncorrected panel. White measured {}; uncorrected {}; corrected {}. Gray 128 \
             measured {:.2} cd/m²; uncorrected {:.2}; corrected {:.2}.{shares} Try again after restarting the PC. If it \
             happens again, this display's graphics driver probably ignores these profiles",
            show(white),
            show(bare[0]),
            show(calibrated[0]),
            gray.y,
            bare[1].y,
            calibrated[1].y
        ));
    }
    Ok(())
}

/// The refinement only corrects small errors in how Windows applies the
/// pass 1 profile. If it has to remix the channels heavily, the bare panel
/// was not measured bare (usually: Windows was still using the previous
/// profile), and a profile built from it would be wrong.
fn check_refinement(first: &Mat3, refined: &Mat3) -> Result<(), String> {
    let Some(change) = first.inverse().map(|f| f * *refined) else {
        return Err("the pass 1 matrix is not invertible".into());
    };
    let scale = (0..3).map(|i| change.0[i][i]).sum::<f64>() / 3.0;
    let worst = (0..3)
        .flat_map(|i| (0..3).map(move |j| (i, j)))
        .map(|(i, j)| (change.0[i][j] / scale - if i == j { 1.0 } else { 0.0 }).abs())
        .fold(0.0, f64::max);
    if worst > 0.08 {
        return Err(format!(
            "the panel did not respond as measured (the correction would change a channel by {:.0}%). \
             Most likely Windows was still using the previous profile while the bare panel was measured. \
             Nothing was kept; run the calibration again",
            worst * 100.0
        ));
    }
    Ok(())
}

/// The primaries a space declares, and how far each channel is dimmed.
fn fmt_space(space: &DeviceSpace) -> String {
    let channels = ["red", "green", "blue"].iter().enumerate().map(|(c, name)| {
        let xyz = cal::xyz_of_column(&space.declared, c);
        format!("  {name:<6} xy {}  channel at {:.1}%", fmt_xy(xyz.xy()), space.gains[c] * 100.0)
    });
    channels.collect::<Vec<_>>().join("\n")
}

fn fmt_mat(m: &Mat3) -> String {
    m.0.iter().map(|r| format!("  {:+.5} {:+.5} {:+.5}", r[0], r[1], r[2])).collect::<Vec<_>>().join("\n")
}

/// UTC timestamp for file names, to the minute.
fn timestamp() -> String {
    crate::web_probe::suite::file_stamp()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refinement_check_rejects_a_heavy_remix() {
        let first = Mat3([[0.98619, 0.0, 0.0], [0.0, 0.98619, 0.0], [0.0, 0.0, 0.98619]]);
        // The matrix from a real run that measured the panel under the old profile.
        let bad = Mat3([[0.57352, 0.34209, 0.04729], [-0.09593, 1.04639, 0.02228], [0.00011, 0.06461, 0.92334]]);
        assert!(check_refinement(&first, &bad).is_err());
        let nudge = Mat3([[0.97, 0.01, 0.0], [0.005, 0.99, 0.0], [0.0, 0.01, 0.95]]);
        assert!(check_refinement(&first, &nudge).is_ok());
    }
}
