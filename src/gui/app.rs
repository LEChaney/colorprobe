//! Application state and the top-level layout. Each tab's contents live in
//! its own module ([`super::probe_tab`], [`super::check_tab`],
//! [`super::ambient_tab`], [`super::sensor_tab`], [`super::learn_tab`]).

use std::path::PathBuf;
use std::time::{Duration, Instant};

use egui::{Color32, RichText};

use crate::color::calibration::{Calibration, CalibrationSource};
use crate::color::mhc2_calibration::{Targets, WhiteTarget};
use crate::color::rgb_space::TransferFunction;
use crate::display_calibration;
use crate::color::patch_color::{KnownColor, PatchColor, StandardSpace};
use crate::color::{ccss, ccss_match};
use crate::explain::color_source::DisplaySources;
use crate::platform::ProfileSetup;
use crate::color::rgb_space::RgbSpace;
use crate::color::xyz::Xyz;
use crate::device::Identity;
use crate::device::eeprom::SensorCurves;
use crate::device::measure::MeasureSettings;
use crate::color::gamut::Triangle;
use crate::explain::accuracy::{self, SpaceResult, TestSpace};
use crate::explain::display_check::DisplayCheck;
use crate::explain::reading::{self, ColorHandling, Insight};
use crate::explain::tone_curve::{self, ToneCurve};
use crate::platform::{self, ColorMode, DisplayInfo};
use crate::session::{Measurement, UnlockPolicy};

use super::patch::Patch;
use super::screenshot::{self, Tour, TourAction};
use super::web_tab::WebRun;
use super::worker::{Event, Request, Worker};
use crate::web_probe::WebPatch;
use crate::web_probe::suite::Suite;

/// Connection state of the instrument.
pub enum DeviceState {
    Disconnected,
    Busy(String),
    Locked(Identity),
    Ready { identity: Identity, curves: SensorCurves },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Probe,
    DisplayCheck,
    Ambient,
    Sensor,
    Spaces,
    Web,
    Learn,
}

/// One finished probe, with its explanation.
pub struct Probe {
    pub requested: Option<PatchColor>,
    /// The display the reading was taken on, if known.
    /// The patch was converted with the display's profile.
    pub converted: bool,
    pub display: Option<String>,
    pub measurement: Measurement,
    pub calibration: String,
    pub insights: Vec<Insight>,
}

/// What an outstanding measurement request is for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Purpose {
    Probe { requested: Option<PatchColor> },
    CheckStep,
    WebStep,
    /// Room light, through the diffuser.
    Ambient,
}

/// The patches of the native gamut check (see [`crate::explain::display_check::NATIVE_STEPS`]).
pub use crate::explain::display_check::NATIVE_STEPS as CHECK_STEPS;

/// Which kind of measurement sequence is running.
#[derive(Debug, Clone, PartialEq)]
pub enum RunKind {
    /// White, black and the native primaries ([`CHECK_STEPS`]).
    Native,
    /// Color space accuracy tests, one block of patches per space.
    Accuracy(Vec<TestSpace>),
    /// The sRGB test again, with the display's profiles removed.
    NoProfile,
    /// SDR white, then a luminance ladder in absolute scRGB (HDR mode only).
    HdrLadder,
    /// One batch of an MHC2 display calibration ([`App::display_cal`]).
    Calibrate,
}

/// Progress through a display check or accuracy test.
pub struct CheckRun {
    pub kind: RunKind,
    /// Label and color of every step, in order.
    pub steps: Vec<(String, PatchColor)>,
    pub step: usize,
    pub results: Vec<Xyz>,
    /// Wait for the display to settle after changing the patch.
    pub measure_after: Instant,
    pub waiting: bool,
    /// Light that varies even when a color is measured again is the screen's
    /// own flicker: no reason to repeat any more readings.
    pub flickers: bool,
    /// This step's reading was already repeated because the light varied.
    pub varied: bool,
    /// The display's color mode during the check, if known.
    pub mode: Option<ColorMode>,
    /// Don't measure until Windows uses this profile (calibration), and give
    /// up at the deadline.
    pub wait_profile: Option<(display_calibration::ProfileWait, Instant)>,
}

/// A measurement run waiting for the user to confirm the spectral correction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PendingRun {
    /// A single reading on the Probe page.
    Probe,
    DisplayCheck,
    AccuracyTest,
    ProfileComparison,
    WebRun,
    HdrLadder,
    Calibrate,
}

pub struct App {
    /// Shown as a dialog: confirm the spectral correction, then start.
    pub pending_run: Option<PendingRun>,
    /// The user confirmed the correction for Probe page readings. Reset when
    /// the instrument reconnects, since that goes back to the generic one.
    probe_correction_confirmed: bool,
    /// A Probe page reading waits for the patch color to settle.
    probe_queued: bool,
    worker: Worker,
    pub explain: reading::Context,
    pub reference_spaces: Vec<(RgbSpace, Color32)>,

    pub device: DeviceState,
    pub calibration: Option<Calibration>,
    pub ccss_files: Vec<PathBuf>,
    pub error: Option<String>,
    pub tab: Tab,

    pub patch: Patch,
    /// User option: where Windows doesn't manage colors, convert patches with
    /// the display's profile, like a color-managed app. Applies to the Probe
    /// page and the accuracy test; other checks need the raw values. On by
    /// default, so results compare with a calibration's own.
    pub convert_with_profile: bool,
    /// When the patch window is off, the color another app is showing
    /// (so the probe can compare against it). `None` = unknown.
    pub external_color: Option<KnownColor>,
    /// When the patch window is off, the display the sensor is on (GDI name).
    pub sensor_display: Option<String>,
    /// All displays and their color modes, refreshed now and then.
    pub displays: Vec<DisplayInfo>,
    displays_checked: Instant,
    pub settings: MeasureSettings,
    pub continuous: bool,
    pub probes: Vec<Probe>,
    /// Measured white of the current display, for relative luminance.
    pub white_reference: Option<Xyz>,

    pending: Option<(u64, Purpose)>,
    /// When the pending reading was asked for.
    measuring_since: Instant,
    /// A reading that has just arrived: when, its tag, and what it is.
    arrived: Option<(Instant, u64, Measurement)>,
    /// Readings this calibration had to repeat.
    repeated: usize,
    next_tag: u64,
    pub check: Option<CheckRun>,
    pub last_check: Option<DisplayCheck>,
    /// The native gamut measured last, by a display check or a calibration,
    /// and the GDI name of its display.
    native_gamut: Option<(String, Triangle)>,
    /// Corrections ranked by how well they fit the last check's primaries.
    pub corrections: super::corrections::Corrections,
    /// The correction file shown in the Sensor tab's spectrum viewer.
    pub spectrum_file: Option<PathBuf>,
    /// Which spaces the accuracy test covers (in [`TestSpace::ALL`] order).
    pub accuracy_selected: [bool; 4],
    pub last_accuracy: Vec<SpaceResult>,
    /// The display's color mode during the last accuracy test.
    pub last_accuracy_mode: Option<ColorMode>,
    /// `last_accuracy` was measured with patches converted with the display's profile.
    pub last_accuracy_converted: bool,
    /// Measured together with `last_accuracy`.
    pub last_tone: Option<ToneCurve>,
    /// The gamut to draw with `last_accuracy`, and its label.
    pub last_accuracy_gamut: Option<(Triangle, &'static str)>,
    /// `last_accuracy` is the "after" check of a calibration.
    pub accuracy_from_calibration: bool,
    /// Scroll to the accuracy results in the next frame.
    pub show_accuracy: bool,
    /// Scroll to the white adjustment panel in the next frame.
    pub show_white_adjustment: bool,
    /// The white adjustment was waiting for the user in the last frame.
    white_adjustment_waiting: bool,
    /// Report of the last Windows HDR ladder.
    pub hdr_ladder_report: Option<String>,
    /// The MHC2 calibration in progress, if any.
    pub display_cal: Option<display_calibration::Flow>,
    /// What the calibration aims for, and its optional steps.
    pub cal_targets: Targets,
    pub cal_steps: display_calibration::Steps,
    /// Report of the last calibration (finished or failed).
    pub display_cal_report: Option<String>,
    /// Which space's accuracy results are shown.
    pub accuracy_view: usize,
    /// User option: switch ACM off for the display check, then back on.
    pub acm_off_during_check: bool,
    /// A display whose ACM this app switched off and must switch back on.
    acm_to_restore: Option<String>,
    /// Profile associations this app removed and must put back (display, what was there).
    profiles_to_restore: Option<(String, ProfileSetup)>,
    /// What Windows knows about the patch window's display (GDI name, sources).
    pub color_sources: Option<(String, DisplaySources)>,
    /// sRGB results with the current profile and with none.
    pub profile_comparison: Option<(SpaceResult, SpaceResult)>,

    pub learn_topic: usize,
    pub spaces: super::spaces_tab::SpacesState,
    pub web: super::web_tab::WebState,
    pub ambient: super::ambient_tab::AmbientState,

    tour: Option<Tour>,
    /// Result message of the last "Save screenshot", set by egui's callback.
    screenshot_status: std::sync::Arc<std::sync::Mutex<Option<String>>>,
    pub info: Option<String>,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>) -> App {
        super::dpi_drag::install(cc);
        let ctx = cc.egui_ctx.clone();
        let worker = Worker::spawn(move || ctx.request_repaint());
        worker.send(Request::Connect(UnlockPolicy::UserKeysOnly));
        let tour = Tour::from_env();
        let mut patch = Patch::default();
        if tour.is_some() {
            // Show the wide-gamut controls in the tour's screenshots.
            patch.open = true;
            patch.color = PatchColor::Encoded {
                space: StandardSpace::Rec2020,
                rgb: [1.0, 0.0, 0.0],
            };
        }
        let mut web = super::web_tab::WebState::default();
        if tour.is_some() {
            // Show a running server in the tour's screenshot (this PC only).
            web.server = crate::web_probe::WebProbe::start("127.0.0.1", 0).ok();
        }
        App {
            worker,
            explain: reading::Context::new(),
            reference_spaces: vec![
                (RgbSpace::srgb(), Color32::from_rgb(30, 30, 30)),
                (RgbSpace::display_p3(), Color32::from_rgb(200, 60, 0)),
                (RgbSpace::adobe_rgb(), Color32::from_rgb(130, 30, 130)),
                (RgbSpace::rec2020(), Color32::from_rgb(40, 70, 200)),
            ],
            device: DeviceState::Busy("Connecting…".into()),
            calibration: None,
            ccss_files: ccss::discover_files(),
            error: None,
            tab: Tab::Probe,
            patch,
            convert_with_profile: true,
            external_color: None,
            sensor_display: None,
            displays: platform::displays(),
            displays_checked: Instant::now(),
            settings: MeasureSettings::default(),
            continuous: false,
            probes: Vec::new(),
            white_reference: None,
            pending: None,
            measuring_since: Instant::now(),
            arrived: None,
            repeated: 0,
            next_tag: 1,
            check: None,
            last_check: None,
            native_gamut: None,
            corrections: Default::default(),
            spectrum_file: None,
            accuracy_selected: [true; 4],
            last_accuracy: Vec::new(),
            last_accuracy_mode: None,
            last_accuracy_converted: false,
            last_tone: None,
            last_accuracy_gamut: None,
            accuracy_from_calibration: false,
            show_accuracy: false,
            show_white_adjustment: false,
            white_adjustment_waiting: false,
            hdr_ladder_report: None,
            display_cal: None,
            cal_targets: Targets { white: WhiteTarget::D65, tone: TransferFunction::Gamma(2.2) },
            cal_steps: display_calibration::Steps::default(),
            display_cal_report: None,
            accuracy_view: 0,
            acm_off_during_check: false,
            acm_to_restore: None,
            profiles_to_restore: None,
            color_sources: None,
            profile_comparison: None,
            learn_topic: 0,
            spaces: Default::default(),
            web,
            ambient: Default::default(),
            tour,
            pending_run: None,
            probe_correction_confirmed: false,
            probe_queued: false,
            screenshot_status: Default::default(),
            info: None,
        }
    }

    // ----- commands the tabs call ----------------------------------------

    pub fn is_ready(&self) -> bool {
        matches!(self.device, DeviceState::Ready { .. })
    }

    pub fn is_measuring(&self) -> bool {
        self.pending.is_some()
    }

    pub fn connect(&mut self, policy: UnlockPolicy) {
        self.error = None;
        self.worker.send(Request::Connect(policy));
    }

    pub fn use_generic(&mut self) {
        self.worker.send(Request::UseGeneric);
    }

    /// Rank the known correction files against a check's native primaries.
    fn rank_corrections(&mut self, check: &DisplayCheck) {
        let (DeviceState::Ready { curves, .. }, Some(cal)) = (&self.device, &self.calibration) else { return };
        let Some(display) = ccss_match::Fingerprint::from_xyz(cal, [check.red, check.green, check.blue], check.white)
        else {
            return;
        };
        let model = self.measured_display().map(|d| d.friendly_name.clone()).unwrap_or_default();
        let matcher = ccss_match::Matcher { sensors: curves, observer: &self.explain.observer, display, model: &model };
        self.corrections.rank(&self.ccss_files, &matcher);
    }

    /// The connected instrument's sensor curves.
    pub fn sensor_curves(&self) -> Option<&crate::device::eeprom::SensorCurves> {
        match &self.device {
            DeviceState::Ready { curves, .. } => Some(curves),
            _ => None,
        }
    }

    pub fn use_ccss(&mut self, path: PathBuf) {
        self.worker.send(Request::UseCcss(path));
    }

    /// What the probe should compare against right now.
    pub fn current_request(&self) -> Option<PatchColor> {
        if self.patch.open {
            Some(self.patch.color)
        } else {
            self.external_color.map(|c| c.request())
        }
    }

    /// The display being measured: the patch window's, or the one the user picked.
    pub fn measured_display(&self) -> Option<&DisplayInfo> {
        if self.patch.open {
            self.patch.display.as_ref()
        } else {
            let name = self.sensor_display.as_deref()?;
            self.displays.iter().find(|d| d.device_name == name)
        }
    }

    fn measured_mode(&self) -> Option<ColorMode> {
        self.measured_display().map(|d| d.mode)
    }

    pub fn measure(&mut self, purpose: Purpose) {
        if self.pending.is_some() || !self.is_ready() {
            return;
        }
        let tag = self.next_tag;
        self.next_tag += 1;
        self.pending = Some((tag, purpose));
        self.measuring_since = Instant::now();
        self.error = None;
        self.worker.send(match purpose {
            Purpose::Ambient => Request::MeasureAmbient { tag },
            _ => Request::Measure { tag, settings: self.settings },
        });
    }

    /// Is the instrument free for a room light reading?
    pub fn can_measure_ambient(&self) -> bool {
        self.is_ready()
            && !self.is_measuring()
            && self.check.is_none()
            && self.web.run.is_none()
            && self.display_cal.is_none()
    }

    /// Can ACM be switched off for the check? Only when the patch window is
    /// on a display that has ACM on.
    pub fn can_switch_acm_off(&self) -> bool {
        self.patch.open && self.patch.display.as_ref().is_some_and(|d| d.mode == ColorMode::AutoColorManaged)
    }

    pub fn start_display_check(&mut self) {
        let mut settle = Duration::from_millis(1500);
        let mut mode = self.patch.display.as_ref().map(|d| d.mode);
        if self.acm_off_during_check && self.can_switch_acm_off() {
            let name = self.patch.display.as_ref().map(|d| d.device_name.clone()).unwrap_or_default();
            match platform::set_auto_color_management(&name, false) {
                Ok(()) => {
                    self.acm_to_restore = Some(name);
                    mode = Some(ColorMode::Sdr);
                    // The display briefly reconfigures when the mode changes.
                    settle = Duration::from_secs(4);
                }
                Err(e) => {
                    self.error = Some(format!("Could not switch ACM off: {e}"));
                    return;
                }
            }
        }
        let steps = CHECK_STEPS.iter().map(|(n, c)| ((*n).to_owned(), *c)).collect();
        self.start_run(RunKind::Native, steps, settle, mode);
    }

    /// Start an MHC2 calibration of the patch window's display.
    pub fn start_display_calibration(&mut self) {
        let Some(display) = self.patch.display.clone() else {
            self.error = Some("Open the patch window on the display to calibrate first.".into());
            return;
        };
        match display_calibration::Flow::start(&display, self.cal_targets, self.cal_steps) {
            Ok((flow, batch)) => {
                self.display_cal = Some(flow);
                self.repeated = 0;
                self.display_cal_report = None;
                self.start_run(RunKind::Calibrate, batch.patches, batch.settle_first, Some(display.mode));
                if let Some(run) = self.check.as_mut() {
                    run.wait_profile = batch.wait_for.map(|w| (w, Instant::now() + display_calibration::PROFILE_TIMEOUT));
                }
            }
            Err(e) => self.error = Some(e),
        }
    }

    /// Stop a calibration in progress and put the previous profile back.
    fn abort_display_calibration(&mut self) {
        if let Some(mut flow) = self.display_cal.take() {
            flow.abort();
            let report = format!("{}
Cancelled: the previous profile is the default again.", flow.report());
            save_stopped_report(&flow, &self.calibration_label(), &report);
            self.display_cal_report = Some(report);
        }
    }

    /// A calibration batch finished: hand over the readings, start the next.
    fn on_calibration_batch(&mut self, results: Vec<Xyz>) {
        let mode = self.patch.display.as_ref().map(|d| d.mode);
        let correction = self.calibration_label();
        let Some(flow) = self.display_cal.as_mut() else { return };
        match flow.advance(&results) {
            Ok(Some(batch)) => {
                // SDR content brightness may have changed, and scRGB patches scale with it.
                self.patch.refresh_display_soon();
                let wait = batch.wait_for.clone();
                self.start_run(RunKind::Calibrate, batch.patches, batch.settle_first, mode);
                if let Some(run) = self.check.as_mut() {
                    run.wait_profile = wait.map(|w| (w, Instant::now() + display_calibration::PROFILE_TIMEOUT));
                }
            }
            Ok(None) => {
                let repeated = match self.repeated {
                    0 => String::new(),
                    n => format!("\nReadings repeated because the patch was covered or the light changed: {n}\n"),
                };
                let report = format!("Spectral correction: {correction}\n{}{repeated}", flow.report());
                if let Some(path) = flow.final_profile_path() {
                    let txt = path.with_extension("txt");
                    if std::fs::write(&txt, &report).is_ok() {
                        self.info = Some(format!("Calibration finished. Report saved to {}", txt.display()));
                    }
                }
                let gamut = flow.native_gamut();
                // Any older results were measured through the previous profile.
                if let Some(after) = flow.accuracy_after().cloned() {
                    self.last_accuracy = vec![after];
                    self.last_tone = flow.tone_after().cloned();
                    self.last_accuracy_mode = mode;
                    // Without ACM the calibration converts its own patches.
                    self.last_accuracy_converted = mode == Some(ColorMode::Sdr);
                    self.accuracy_view = 0;
                    self.accuracy_from_calibration = true;
                    self.show_accuracy = true;
                }
                self.display_cal = None;
                self.remember_gamut(gamut);
                self.last_accuracy_gamut = self.gamut_to_show();
                self.display_cal_report = Some(report);
                self.patch.color = PatchColor::ScRgb([1.0, 1.0, 1.0]);
            }
            Err(e) => {
                flow.abort();
                let report = format!("{}\nFailed: {e}. The previous profile is the default again.", flow.report());
                save_stopped_report(flow, &correction, &report);
                self.display_cal_report = Some(report);
                self.display_cal = None;
                self.error = Some(format!("Calibration failed: {e}"));
            }
        }
    }

    /// Is the patch window on a display in Windows HDR mode?
    pub fn patch_display_is_hdr(&self) -> bool {
        self.patch.display.as_ref().is_some_and(|d| d.mode == ColorMode::Hdr)
    }

    /// Measure Windows' own HDR path: SDR white, then gray at each ladder
    /// luminance, sent as scRGB so Windows outputs it as absolute PQ.
    pub fn start_hdr_ladder(&mut self) {
        if !self.patch_display_is_hdr() {
            self.error = Some("The Windows HDR test needs the patch window on a display with HDR turned on.".into());
            return;
        }
        // The patch window's scRGB means "1.0 = SDR white" and is scaled by
        // SDR white / 80 on the way out, so divide by SDR white to ask for
        // absolute luminance.
        let Some(sdr_white) = self.patch.display.as_ref().and_then(|d| d.sdr_white_nits) else {
            self.error = Some("Windows didn't report this display's SDR white level, needed for the HDR test.".into());
            return;
        };
        let mut steps = vec![("SDR white".to_owned(), PatchColor::Untagged8([255, 255, 255]))];
        steps.extend(
            crate::web_probe::suite::PQ_LADDER
                .iter()
                .map(|&n| (format!("{n:.0} cd/m²"), PatchColor::ScRgb([n / sdr_white; 3]))),
        );
        let mode = self.patch.display.as_ref().map(|d| d.mode);
        self.start_run(RunKind::HdrLadder, steps, Duration::from_millis(1500), mode);
    }

    /// Start the color space accuracy test for the selected spaces.
    pub fn start_accuracy_test(&mut self) {
        let spaces: Vec<TestSpace> = TestSpace::ALL
            .into_iter()
            .zip(self.accuracy_selected)
            .filter_map(|(s, on)| on.then_some(s))
            .collect();
        if spaces.is_empty() {
            return;
        }
        let mut steps: Vec<(String, PatchColor)> = spaces
            .iter()
            .flat_map(|space| {
                accuracy::test_patches(*space)
                    .into_iter()
                    .map(move |p| (format!("{} {}", space.short_name(), p.name), p.color))
            })
            .collect();
        steps.extend(self.tone_patches());
        let mode = self.patch.display.as_ref().map(|d| d.mode);
        self.start_run(RunKind::Accuracy(spaces), steps, Duration::from_millis(1500), mode);
    }

    /// The grays an accuracy test adds for the tone curve: PQ levels in HDR.
    pub fn tone_patches(&self) -> Vec<(String, PatchColor)> {
        match self.patch.display.as_ref().filter(|d| d.mode == ColorMode::Hdr) {
            // HDR levels can't be asked for without knowing SDR white.
            Some(d) => d.sdr_white_nits.map_or(Vec::new(), |white| tone_curve::patches(Some(white))),
            None => tone_curve::patches(None),
        }
    }

    fn start_run(&mut self, kind: RunKind, steps: Vec<(String, PatchColor)>, settle: Duration, mode: Option<ColorMode>) {
        self.probe_queued = false;
        self.patch.open = true;
        self.patch.color = steps[0].1;
        self.check = Some(CheckRun {
            kind,
            steps,
            step: 0,
            results: Vec::new(),
            measure_after: Instant::now() + settle,
            waiting: false,
            flickers: false,
            varied: false,
            mode,
            wait_profile: None,
        });
    }

    /// Switch Windows ACM on or off for the patch window's display (manual toggle).
    pub fn set_patch_display_acm(&mut self, on: bool) {
        let Some(name) = self.patch.display.as_ref().map(|d| d.device_name.clone()) else { return };
        match platform::set_auto_color_management(&name, on) {
            Ok(()) => {
                // A manual change replaces any pending automatic restore.
                if self.acm_to_restore.as_deref() == Some(name.as_str()) {
                    self.acm_to_restore = None;
                }
                self.patch.refresh_display_soon();
                self.displays = platform::displays();
            }
            Err(e) => self.error = Some(format!("Could not change Auto Color Management: {e}")),
        }
    }

    pub fn cancel_display_check(&mut self) {
        self.check = None;
        self.abort_display_calibration();
        self.restore_acm();
        self.restore_profiles();
    }

    /// Keep a native gamut just measured on the patch window's display.
    fn remember_gamut(&mut self, gamut: Option<Triangle>) {
        if let (Some(display), Some(gamut)) = (&self.patch.display, gamut) {
            self.native_gamut = Some((display.device_name.clone(), gamut));
        }
    }

    /// The measured native gamut of the patch window's display. Not that of
    /// another display measured earlier.
    pub fn measured_gamut(&self) -> Option<Triangle> {
        let device = &self.patch.display.as_ref()?.device_name;
        self.native_gamut.as_ref().filter(|(d, _)| d == device).map(|(_, gamut)| *gamut)
    }

    /// The gamut to draw for the patch window's display, and its label: as
    /// measured, or else as the display reports it to apps.
    pub fn gamut_to_show(&self) -> Option<(Triangle, &'static str)> {
        if let Some(gamut) = self.measured_gamut() {
            return Some((gamut, "this display"));
        }
        let device = &self.patch.display.as_ref()?.device_name;
        let (_, sources) = self.color_sources.as_ref().filter(|(d, _)| d == device)?;
        let d = sources.dxgi.as_ref()?;
        Some((Triangle { red: d.red, green: d.green, blue: d.blue }, "this display (as reported)"))
    }

    /// The last sRGB accuracy result, if the last test included sRGB as plain
    /// 8-bit values (not converted with the display's profile).
    pub fn last_srgb(&self) -> Option<&SpaceResult> {
        if self.last_accuracy_converted {
            return None;
        }
        self.last_accuracy.iter().find(|r| r.space == TestSpace::Srgb8)
    }

    /// Read (again) what Windows knows about the patch window's display.
    pub fn refresh_color_sources(&mut self) {
        self.color_sources = self
            .patch
            .display
            .as_ref()
            .map(|d| (d.device_name.clone(), DisplaySources::read(&d.device_name)));
    }

    /// Remove the display's profiles, run the sRGB test, then put them back.
    pub fn start_profile_comparison(&mut self) {
        let Some(name) = self.patch.display.as_ref().map(|d| d.device_name.clone()) else { return };
        match platform::remove_profiles(&name) {
            Ok(saved) => self.profiles_to_restore = Some((name, saved)),
            Err(e) => {
                self.error = Some(format!("Could not remove the display's profiles: {e}"));
                return;
            }
        }
        let steps = accuracy::test_patches(TestSpace::Srgb8)
            .into_iter()
            .map(|p| (format!("no profile: {}", p.name), p.color))
            .collect();
        let mode = self.patch.display.as_ref().map(|d| d.mode);
        // Windows takes a moment to reload the display's color pipeline.
        self.start_run(RunKind::NoProfile, steps, Duration::from_secs(4), mode);
    }

    /// Put back profile associations this app removed.
    fn restore_profiles(&mut self) {
        if let Some((name, saved)) = self.profiles_to_restore.take()
            && let Err(e) = platform::restore_profiles(&name, &saved)
        {
            self.error = Some(format!(
                "Could not restore the color profiles of {name}: {e}. Re-add {} in Color Management.",
                saved.profiles.join(", ")
            ));
        }
        self.refresh_color_sources();
    }

    /// Switch ACM back on if this app switched it off.
    fn restore_acm(&mut self) {
        if let Some(name) = self.acm_to_restore.take()
            && let Err(e) = platform::set_auto_color_management(&name, true)
        {
            self.error = Some(format!(
                "Could not switch Auto Color Management back on for {name}: {e}. \
                 Turn it on again in Windows Settings → Display."
            ));
        }
    }

    /// Ask to start a run: first the user confirms the spectral correction,
    /// since the right one depends on which screen the sensor is on.
    pub fn request_run(&mut self, run: PendingRun) {
        if self.tour.is_some() {
            self.start_pending(run);
        } else {
            self.pending_run = Some(run);
        }
    }

    /// Take one reading for the Probe page. The first one asks the user to
    /// confirm the spectral correction; later ones start right away.
    pub fn request_probe(&mut self) {
        // Not before the color has been on screen for a moment: `tick` asks again.
        self.probe_queued = self.probe_correction_confirmed && !self.patch.is_settled();
        if self.probe_queued {
            return;
        }
        if self.probe_correction_confirmed {
            let requested = self.current_request();
            self.measure(Purpose::Probe { requested });
        } else if self.pending_run.is_none() {
            self.request_run(PendingRun::Probe);
        }
    }

    fn start_pending(&mut self, run: PendingRun) {
        match run {
            PendingRun::Probe => {
                self.probe_correction_confirmed = true;
                self.request_probe();
            }
            PendingRun::DisplayCheck => self.start_display_check(),
            PendingRun::AccuracyTest => self.start_accuracy_test(),
            PendingRun::ProfileComparison => self.start_profile_comparison(),
            PendingRun::WebRun => self.start_web_run(),
            PendingRun::HdrLadder => self.start_hdr_ladder(),
            PendingRun::Calibrate => self.start_display_calibration(),
        }
    }

    /// Is a display-specific correction (not the generic one) in use?
    pub fn has_spectral_correction(&self) -> bool {
        matches!(self.calibration.as_ref().map(|c| &c.source), Some(CalibrationSource::Ccss { .. }))
    }

    fn confirm_correction_dialog(&mut self, ctx: &egui::Context) {
        let Some(run) = self.pending_run else { return };
        let mut start = false;
        let mut cancel = false;
        egui::Modal::new(egui::Id::unique("confirm_correction")).show(ctx, |ui| {
            ui.set_max_width(460.0);
            ui.heading(if run == PendingRun::Probe {
                "Spectral correction for your readings"
            } else {
                "Spectral correction for this run"
            });
            ui.label(
                "The right correction depends on the screen the sensor is on. Check it matches \
                 this screen before measuring.",
            );
            ui.add_space(6.0);
            ui.label(egui::RichText::new(format!("In use: {}", self.calibration_label())).strong());
            if run == PendingRun::Probe {
                ui.small(
                    "Asked once, before the first reading. If you move the sensor to another screen, change it under \"3. Spectral correction\" on the Probe page.",
                );
            }
            if !self.has_spectral_correction() {
                ui.colored_label(
                    egui::Color32::from_rgb(230, 160, 40),
                    "No spectral correction is selected. Readings will use the sensor's generic \
                     calibration, which can be off by 0.01 or more in xy on wide-gamut and OLED screens.",
                );
            }
            ui.add_space(6.0);
            super::probe_tab::calibration_picker(self, ui);
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let label = match (run, self.has_spectral_correction()) {
                    (PendingRun::Probe, true) => "Measure",
                    (PendingRun::Probe, false) => "Measure without a correction",
                    (_, true) => "Run",
                    (_, false) => "Run without a correction",
                };
                if ui.add_enabled(self.is_ready(), egui::Button::new(egui::RichText::new(label).strong())).clicked() {
                    start = true;
                }
                if ui.button("Cancel").clicked() {
                    cancel = true;
                }
            });
        });
        if start {
            self.pending_run = None;
            self.start_pending(run);
        } else if cancel {
            self.pending_run = None;
            if run == PendingRun::Probe {
                // Otherwise continuous mode would ask again right away.
                self.continuous = false;
            }
        }
    }

    pub fn calibration_label(&self) -> String {
        match self.calibration.as_ref().map(|c| &c.source) {
            None => "none".into(),
            Some(CalibrationSource::Generic) => "Generic (no spectral correction)".into(),
            Some(CalibrationSource::Ccss { display, technology }) => format!("{technology} — {display}"),
        }
    }

    // ----- event handling ------------------------------------------------

    fn handle_events(&mut self) {
        for event in self.worker.poll() {
            match event {
                Event::Busy(msg) => self.device = DeviceState::Busy(msg),
                Event::Connected { identity, curves } => {
                    self.device = DeviceState::Ready { identity, curves };
                    self.probe_correction_confirmed = false;
                }
                Event::Locked { identity } => self.device = DeviceState::Locked(identity),
                Event::CalibrationChanged(c) => self.calibration = Some(c),
                Event::Measured { tag, measurement } => self.arrived = Some((Instant::now(), tag, measurement)),
                Event::Failed { tag, message } => {
                    if tag.is_some() && self.pending.map(|p| p.0) == tag {
                        self.pending = None;
                        self.continuous = false;
                        self.ambient.continuous = false;
                        if self.check.take().is_some() {
                            self.restore_acm();
                            self.abort_display_calibration();
                        }
                        self.web.run = None;
                    }
                    if !self.is_ready() && tag.is_none() {
                        self.device = DeviceState::Disconnected;
                    }
                    self.error = Some(message);
                }
            }
        }
    }

    /// Use a reading that has arrived, unless something was in front of the
    /// patch or the light changed: then measure the same color again.
    fn take_reading(&mut self, ctx: &egui::Context) {
        let Some((at, tag, measurement)) = self.arrived else { return };
        let of_patch = self.patch.open && matches!(self.pending, Some((_, Purpose::Probe { .. } | Purpose::CheckStep)));
        if of_patch && at.elapsed() < super::patch::COVER_NOTICE {
            ctx.request_repaint_after(super::patch::COVER_NOTICE);
            return;
        }
        self.arrived = None;
        if of_patch && (self.patch.covered_since(self.measuring_since) || self.light_varied(&measurement)) {
            match self.pending.take() {
                Some((_, Purpose::CheckStep)) => {
                    self.repeated += 1;
                    if let Some(run) = self.check.as_mut() {
                        run.waiting = false;
                    }
                }
                _ => self.probe_queued = true,
            }
            return;
        }
        self.on_measured(tag, measurement);
    }

    /// In a run: did the light change during this reading in a way that
    /// measuring once more could fix?
    fn light_varied(&mut self, measurement: &Measurement) -> bool {
        // While white is being adjusted, the light changes on purpose.
        let adjusting = self.display_cal.as_ref().is_some_and(|f| f.white_balance().is_some());
        let Some(run) = self.check.as_mut() else { return false };
        if measurement.reading.steady || adjusting || run.flickers {
            return false;
        }
        run.flickers = run.varied;
        run.varied = true;
        !run.flickers
    }

    fn on_measured(&mut self, tag: u64, measurement: Measurement) {
        let Some((pending_tag, purpose)) = self.pending else { return };
        if pending_tag != tag {
            return;
        }
        self.pending = None;
        match purpose {
            Purpose::Probe { requested } => {
                let converted = self.patch.open && self.patch.is_converting();
                let handling = if converted { Some(ColorHandling::App) } else { self.measured_mode().map(ColorHandling::from) };
                let insights = reading::explain(
                    &self.explain,
                    measurement.xyz,
                    requested,
                    self.white_reference,
                    handling,
                );
                self.probes.push(Probe {
                    requested,
                    converted,
                    display: self.measured_display().map(DisplayInfo::short_name),
                    measurement,
                    calibration: self.calibration_label(),
                    insights,
                });
                if self.probes.len() > 50 {
                    self.probes.remove(0);
                }
            }
            Purpose::CheckStep => self.on_check_step(measurement.xyz),
            Purpose::WebStep => self.on_web_step(measurement.xyz),
            Purpose::Ambient => self.ambient.add(&self.explain, measurement),
        }
    }

    fn on_check_step(&mut self, xyz: Xyz) {
        let native = self.measured_gamut();
        let gamut_to_show = self.gamut_to_show();
        let Some(run) = self.check.as_mut() else { return };
        run.results.push(xyz);
        run.step += 1;
        run.waiting = false;
        run.varied = false;
        if run.step < run.steps.len() {
            self.patch.color = run.steps[run.step].1;
            run.measure_after = Instant::now() + super::patch::PATCH_SETTLE;
            return;
        }
        if matches!(run.kind, RunKind::Calibrate) {
            let results = std::mem::take(&mut run.results);
            self.check = None;
            self.on_calibration_batch(results);
            return;
        }
        if matches!(run.kind, RunKind::HdrLadder) {
            let body = crate::web_probe::suite::native_hdr_report(run.results[0], &run.results[1..]);
            let report = format!("Spectral correction: {}\n{body}", self.calibration_label());
            match super::web_tab::save_named(&report, "Windows HDR native") {
                Ok(path) => self.info = Some(format!("Windows HDR results saved to {}", path.display())),
                Err(e) => self.error = Some(format!("Could not save the Windows HDR results: {e}")),
            }
            self.hdr_ladder_report = Some(report);
            self.check = None;
            self.patch.color = PatchColor::ScRgb([1.0, 1.0, 1.0]);
            return;
        }
        if matches!(run.kind, RunKind::NoProfile) {
            let without = accuracy::evaluate(TestSpace::Srgb8, &run.results, native.as_ref());
            self.check = None;
            self.restore_profiles();
            self.profile_comparison = self.last_srgb().cloned().map(|with| (with, without));
            return;
        }
        if let RunKind::Accuracy(spaces) = &run.kind {
            let per_space = accuracy::test_patches(TestSpace::Srgb8).len();
            let (colors, grays) = run.results.split_at(run.results.len().min(per_space * spaces.len()));
            self.last_tone = tone_curve::evaluate(run.mode == Some(ColorMode::Hdr), grays);
            self.last_accuracy = spaces
                .iter()
                .zip(colors.chunks(per_space))
                .map(|(space, results)| accuracy::evaluate(*space, results, native.as_ref()))
                .collect();
            self.last_accuracy_mode = run.mode;
            self.last_accuracy_converted = self.patch.is_converting();
            self.last_accuracy_gamut = gamut_to_show;
            self.accuracy_from_calibration = false;
            self.accuracy_view = 0;
            self.check = None;
            self.restore_acm();
            return;
        }
        let check = DisplayCheck::from_native_results(&run.results, run.mode);
        self.rank_corrections(&check);
        self.white_reference = Some(check.white);
        self.remember_gamut(check.triangle());
        self.last_check = Some(check);
        self.check = None;
        self.restore_acm();
        self.patch.color = PatchColor::ScRgb([1.0, 1.0, 1.0]);
    }

    /// Start the selected web probe tests on the connected browser.
    pub fn start_web_run(&mut self) {
        let suites: Vec<Suite> =
            Suite::ALL.into_iter().zip(self.web.selected).filter_map(|(s, on)| on.then_some(s)).collect();
        let Some(server) = &self.web.server else { return };
        let mut areas = Vec::new();
        if self.web.small_pass {
            areas.push(self.web.area);
        }
        if self.web.full_pass {
            areas.push(1.0);
        }
        let mut run = WebRun::new(suites, areas);
        let Some((_, area, first)) = run.patches.first() else { return };
        run.seq = server.set(first, *area);
        self.web.positioning = false;
        self.web.run = Some(run);
    }

    fn on_web_step(&mut self, xyz: Xyz) {
        let (Some(run), Some(server)) = (self.web.run.as_mut(), &self.web.server) else { return };
        run.results.push(xyz);
        run.step += 1;
        run.waiting = false;
        run.shown_at = None;
        if let Some((_, area, next)) = run.patches.get(run.step) {
            run.seq = server.set(next, *area);
            return;
        }
        let reports = run.reports();
        let client = server.client().0;
        let rows: Vec<_> = run
            .patches
            .iter()
            .zip(&run.results)
            .map(|((i, area, p), xyz)| (run.suites[*i], *area, p.label(), *xyz))
            .collect();
        let mut text = format!("Spectral correction: {}\n", self.calibration_label());
        if let Some(c) = &client {
            text.push_str(&crate::web_probe::suite::client_report(c));
            text.push('\n');
        }
        for r in &reports {
            text.push_str(r);
            text.push('\n');
        }
        text.push_str(&crate::web_probe::suite::raw_readings(&rows));
        match super::web_tab::save_results(&text, client.as_ref()) {
            Ok(path) => self.info = Some(format!("Web probe results saved to {}", path.display())),
            Err(e) => self.error = Some(format!("Could not save the web probe results: {e}")),
        }
        self.web.reports.extend(reports);
        self.web.run = None;
        server.set(&WebPatch::Css("#000".into()), 1.0);
    }

    /// Drive the display check and continuous mode forward.
    fn tick(&mut self, ctx: &egui::Context) {
        if let (Some(run), Some(server)) = (self.web.run.as_mut(), &self.web.server) {
            if !run.waiting && self.pending.is_none() {
                let settle = Duration::from_millis(self.web.settle_ms);
                match run.shown_at {
                    None if server.shown(run.seq) => {
                        run.shown_at = Some(Instant::now());
                        ctx.request_repaint_after(settle);
                    }
                    None => ctx.request_repaint_after(Duration::from_millis(100)),
                    Some(t) if t.elapsed() >= settle => {
                        run.waiting = true;
                        self.measure(Purpose::WebStep);
                    }
                    Some(t) => ctx.request_repaint_after(settle.saturating_sub(t.elapsed())),
                }
            }
        } else if self.check.is_some() && !self.patch.open {
            // Whatever is on the screen now, it isn't our patches.
            self.cancel_display_check();
            self.error = Some("The patch window was closed, so the measurement stopped.".into());
        } else if let Some(run) = self.check.as_mut() {
            if let Some((wait, deadline)) = &mut run.wait_profile {
                // Calibration: measure only once Windows uses the new profile.
                if wait.loaded() {
                    run.wait_profile = None;
                    run.measure_after = Instant::now() + display_calibration::PROFILE_SETTLE;
                } else if Instant::now() > *deadline {
                    let name = wait.name.clone();
                    let why = wait.failure();
                    self.check = None;
                    self.abort_display_calibration();
                    self.error = Some(format!(
                        "Windows did not start using {name} within {} s, so the calibration stopped and your \
                         previous profile is the default again. {why}",
                        display_calibration::PROFILE_TIMEOUT.as_secs()
                    ));
                    return;
                } else {
                    let waited = display_calibration::PROFILE_TIMEOUT.saturating_sub(deadline.saturating_duration_since(Instant::now()));
                    if waited > display_calibration::PROFILE_NUDGE && !wait.nudged {
                        wait.nudge();
                    }
                    ctx.request_repaint_after(Duration::from_millis(250));
                    return;
                }
            }
            let Some(run) = self.check.as_mut() else { return };
            if !run.waiting && self.pending.is_none() {
                let now = Instant::now();
                if now >= run.measure_after && !self.patch.is_settled() {
                    ctx.request_repaint_after(Duration::from_millis(50));
                } else if now >= run.measure_after {
                    run.waiting = true;
                    self.measure(Purpose::CheckStep);
                } else {
                    ctx.request_repaint_after(run.measure_after - now);
                }
            }
        } else if self.tab == Tab::Ambient {
            // The diffuser is over the sensor here, so no display readings.
            if self.ambient.continuous && self.can_measure_ambient() {
                self.measure(Purpose::Ambient);
            }
        } else if (self.continuous || self.probe_queued) && self.pending.is_none() && self.is_ready() {
            self.request_probe();
            if self.probe_queued {
                ctx.request_repaint_after(Duration::from_millis(50));
            }
        }
    }

    fn run_tour(&mut self, ctx: &egui::Context) {
        let busy = self.is_measuring() || matches!(self.device, DeviceState::Busy(_));
        let ready = self.is_ready();
        let Some(tour) = self.tour.as_mut() else { return };
        match tour.tick(ctx, ready, busy) {
            TourAction::Wait => {}
            TourAction::Measure => self.measure(Purpose::Probe { requested: None }),
            TourAction::Show(tab) => {
                if tab == Tab::Ambient && self.tab != tab {
                    self.measure(Purpose::Ambient);
                }
                self.tab = tab;
            }
            TourAction::Quit => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
        }
    }

    // ----- layout --------------------------------------------------------

    /// A running check or calibration, so its progress shows on every tab and
    /// without scrolling. When it waits for the user, says so loudly.
    fn run_status(&mut self, ui: &mut egui::Ui) {
        let waiting = self.display_cal.as_ref().is_some_and(|f| f.white_balance().is_some());
        if waiting && !self.white_adjustment_waiting {
            // It has just started waiting: show it, and flash the taskbar.
            self.tab = Tab::DisplayCheck;
            self.show_white_adjustment = true;
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(egui::UserAttentionType::Informational));
        }
        self.white_adjustment_waiting = waiting;
        if waiting {
            let text = RichText::new("⚠ Waiting for you: adjust white, then press Done")
                .strong()
                .color(Color32::BLACK);
            if ui.add(egui::Button::new(text).fill(Color32::from_rgb(240, 170, 40))).clicked() {
                self.tab = Tab::DisplayCheck;
                self.show_white_adjustment = true;
            }
            ui.separator();
            return;
        }
        let Some(run) = self.check.as_ref() else {
            if self.display_cal.is_some() {
                ui.spinner();
                ui.label("Calibrating…");
                ui.separator();
            }
            return;
        };
        if let Some(by) = &self.patch.covered {
            ui.colored_label(Color32::from_rgb(230, 160, 40), format!("⏸ Paused: the patch is {by}"))
                .on_hover_text("The run goes on by itself when the patch is visible again, and repeats the color it was measuring.");
        }
        let total = run.steps.len().max(1);
        let what = if self.display_cal.is_some() { "Calibrating" } else { "Measuring" };
        let name = run.steps.get(run.step).map_or("", |s| s.0.as_str());
        ui.spinner();
        ui.add(egui::ProgressBar::new(run.step as f32 / total as f32).desired_width(120.0));
        let label = ui.label(format!("{what}: {} of {total}", (run.step + 1).min(total)));
        label.on_hover_text(name.to_owned());
        if ui.small_button("Cancel").clicked() {
            self.cancel_display_check();
        }
        ui.separator();
    }

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.heading("colorprobe");
            ui.separator();
            for (tab, label) in [
                (Tab::Probe, "Probe"),
                (Tab::DisplayCheck, "Display check"),
                (Tab::Ambient, "Room light"),
                (Tab::Sensor, "Sensor"),
                (Tab::Spaces, "Color spaces"),
                (Tab::Web, "Web probe"),
                (Tab::Learn, "Learn"),
            ] {
                ui.selectable_value(&mut self.tab, tab, label);
            }
            ui.separator();
            self.device_status(ui);
            ui.separator();
            self.run_status(ui);
            if ui.button("Save screenshot").on_hover_text("Save this window as a PNG").clicked()
                && let Some(path) = rfd::FileDialog::new()
                    .add_filter("PNG image", &["png"])
                    .set_file_name("colorprobe.png")
                    .save_file()
                {
                    screenshot::request_save(ui.ctx(), path, self.screenshot_status.clone());
                }
        });
        if let Some(msg) = self.screenshot_status.lock().expect("lock").take() {
            self.info = Some(msg);
        }
        if let Some(info) = &self.info {
            ui.small(info);
        }
        if let Some(err) = &self.error {
            ui.colored_label(Color32::from_rgb(220, 60, 40), err);
        }
    }

    fn device_status(&mut self, ui: &mut egui::Ui) {
        match &self.device {
            DeviceState::Disconnected => {
                ui.label("No instrument.");
                if ui.button("Connect").clicked() {
                    self.connect(UnlockPolicy::UserKeysOnly);
                }
            }
            DeviceState::Busy(msg) => {
                ui.spinner();
                ui.label(msg);
            }
            DeviceState::Locked(id) => {
                ui.colored_label(
                    Color32::from_rgb(220, 140, 0),
                    format!("{} is locked.", id.product_name.trim()),
                )
                .on_hover_text(
                    "i1Display Pro family instruments must be unlocked before they measure. \
                     They stay unlocked until unplugged.",
                );
                if ui.button("Unlock with ArgyllCMS").on_hover_text(
                    "Runs ArgyllCMS's spotread once (installed with DisplayCAL). \
                     It takes one reading, which unlocks the instrument.",
                ).clicked()
                {
                    self.connect(UnlockPolicy::AllowArgyll);
                }
            }
            DeviceState::Ready { identity, .. } => {
                let serial = identity.serial.as_deref().unwrap_or("?");
                ui.label(RichText::new(format!("● {} ({serial})", identity.product_name.trim())).color(Color32::from_rgb(40, 160, 60)));
                if self.is_measuring() {
                    ui.spinner();
                    ui.label("measuring…");
                }
            }
        }
    }
}

/// Keep the report of a calibration that didn't finish, to find out why
/// later. Not being able to save it is no reason to bother the user.
fn save_stopped_report(flow: &display_calibration::Flow, correction: &str, report: &str) {
    if let Some(path) = flow.stopped_report_path() {
        let _ = std::fs::write(path, format!("Spectral correction: {correction}\n{report}"));
    }
}

impl eframe::App for App {
    fn on_exit(&mut self) {
        // Never leave the user's display with ACM switched off or without its profiles.
        self.restore_acm();
        self.restore_profiles();
        self.abort_display_calibration();
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.handle_events();
        let ctx = ui.ctx().clone();
        self.take_reading(&ctx);
        self.tick(&ctx);
        let runs_converted = self.check.as_ref().is_none_or(|run| matches!(run.kind, RunKind::Accuracy(_)));
        self.patch.convert = self.convert_with_profile && runs_converted;
        // Don't change the color under a display reading in progress.
        self.patch.hold = matches!(self.pending, Some((_, Purpose::Probe { .. } | Purpose::CheckStep)));
        self.patch.guard = self.check.is_some() || self.display_cal.is_some();
        self.patch.update(&ctx);
        if self.displays_checked.elapsed() > Duration::from_secs(3) {
            self.displays = platform::displays();
            self.displays_checked = Instant::now();
        }
        self.run_tour(&ctx);

        self.confirm_correction_dialog(&ctx);
        egui::Panel::top("top").show(ui, |ui| self.top_bar(ui));
        match self.tab {
            Tab::Probe => super::probe_tab::show(self, ui),
            Tab::DisplayCheck => super::check_tab::show(self, ui),
            Tab::Ambient => super::ambient_tab::show(self, ui),
            Tab::Sensor => super::sensor_tab::show(self, ui),
            Tab::Spaces => super::spaces_tab::show(self, ui),
            Tab::Web => super::web_tab::show(self, ui),
            Tab::Learn => super::learn_tab::show(self, ui),
        }
    }
}
