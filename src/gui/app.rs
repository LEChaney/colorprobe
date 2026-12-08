//! Application state and the top-level layout. Each tab's contents live in
//! its own module ([`super::probe_tab`], [`super::check_tab`],
//! [`super::sensor_tab`], [`super::learn_tab`]).

use std::path::PathBuf;
use std::time::{Duration, Instant};

use egui::{Color32, RichText};

use crate::color::calibration::{Calibration, CalibrationSource};
use crate::color::patch_color::{PatchColor, StandardSpace};
use crate::color::xyz::Xy;
use crate::color::ccss;
use crate::color::rgb_space::RgbSpace;
use crate::color::xyz::Xyz;
use crate::device::Identity;
use crate::device::eeprom::SensorCurves;
use crate::device::measure::MeasureSettings;
use crate::explain::display_check::DisplayCheck;
use crate::explain::reading::{self, Insight};
use crate::platform::{self, ColorMode, DisplayInfo};
use crate::session::{Measurement, UnlockPolicy};

use super::patch::Patch;
use super::screenshot::{self, Tour, TourAction};
use super::worker::{Event, Request, Worker};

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
    Sensor,
    Learn,
}

/// One finished probe, with its explanation.
pub struct Probe {
    pub requested: Option<PatchColor>,
    /// The display the reading was taken on, if known.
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
}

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
pub const CHECK_STEPS: [(&str, PatchColor); 8] = [
    ("White", PatchColor::ScRgb([1.0, 1.0, 1.0])),
    ("Black", PatchColor::ScRgb([0.0, 0.0, 0.0])),
    ("Red", PatchColor::ScRgb([4.0, -2.0, -2.0])),
    ("Green", PatchColor::ScRgb([-2.0, 4.0, -2.0])),
    ("Blue", PatchColor::ScRgb([-2.0, -2.0, 4.0])),
    ("Red, further out", PatchColor::ScRgb([8.0, -4.0, -4.0])),
    ("Green, further out", PatchColor::ScRgb([-4.0, 8.0, -4.0])),
    ("Blue, further out", PatchColor::ScRgb([-4.0, -4.0, 8.0])),
];

/// Progress through a display check.
pub struct CheckRun {
    pub step: usize,
    pub results: Vec<Xyz>,
    /// Wait for the display to settle after changing the patch.
    pub measure_after: Instant,
    pub waiting: bool,
    /// The display's color mode during the check, if known.
    pub mode: Option<ColorMode>,
}

pub struct App {
    worker: Worker,
    pub explain: reading::Context,
    pub reference_spaces: Vec<(RgbSpace, Color32)>,

    pub device: DeviceState,
    pub calibration: Option<Calibration>,
    pub ccss_files: Vec<PathBuf>,
    pub error: Option<String>,
    pub tab: Tab,

    pub patch: Patch,
    /// When the patch window is off, the RGB value another app is showing
    /// (so the probe can compare against it). `None` = unknown.
    pub external_rgb: Option<[u8; 3]>,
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
    next_tag: u64,
    pub check: Option<CheckRun>,
    pub last_check: Option<DisplayCheck>,
    /// User option: switch ACM off for the display check, then back on.
    pub acm_off_during_check: bool,
    /// A display whose ACM this app switched off and must switch back on.
    acm_to_restore: Option<String>,

    pub learn_topic: usize,

    tour: Option<Tour>,
    /// Result message of the last "Save screenshot", set by egui's callback.
    screenshot_status: std::sync::Arc<std::sync::Mutex<Option<String>>>,
    pub info: Option<String>,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>) -> App {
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
        App {
            worker,
            explain: reading::Context::new(),
            reference_spaces: vec![
                (RgbSpace::srgb(), Color32::from_rgb(30, 30, 30)),
                (RgbSpace::display_p3(), Color32::from_rgb(200, 60, 0)),
                (RgbSpace::rec2020(), Color32::from_rgb(40, 70, 200)),
            ],
            device: DeviceState::Busy("Connecting…".into()),
            calibration: None,
            ccss_files: ccss::discover_files(),
            error: None,
            tab: Tab::Probe,
            patch,
            external_rgb: None,
            sensor_display: None,
            displays: platform::displays(),
            displays_checked: Instant::now(),
            settings: MeasureSettings::default(),
            continuous: false,
            probes: Vec::new(),
            white_reference: None,
            pending: None,
            next_tag: 1,
            check: None,
            last_check: None,
            acm_off_during_check: false,
            acm_to_restore: None,
            learn_topic: 0,
            tour,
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

    pub fn use_ccss(&mut self, path: PathBuf) {
        self.worker.send(Request::UseCcss(path));
    }

    /// What the probe should compare against right now.
    pub fn current_request(&self) -> Option<PatchColor> {
        if self.patch.open {
            Some(self.patch.color)
        } else {
            self.external_rgb.map(PatchColor::Untagged8)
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
        self.error = None;
        self.worker.send(Request::Measure {
            tag,
            settings: self.settings,
        });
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
        self.patch.open = true;
        self.patch.color = CHECK_STEPS[0].1;
        self.check = Some(CheckRun {
            step: 0,
            results: Vec::new(),
            measure_after: Instant::now() + settle,
            waiting: false,
            mode,
        });
    }

    pub fn cancel_display_check(&mut self) {
        self.check = None;
        self.restore_acm();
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
                }
                Event::Locked { identity } => self.device = DeviceState::Locked(identity),
                Event::CalibrationChanged(c) => self.calibration = Some(c),
                Event::Measured { tag, measurement } => self.on_measured(tag, measurement),
                Event::Failed { tag, message } => {
                    if tag.is_some() && self.pending.map(|p| p.0) == tag {
                        self.pending = None;
                        self.continuous = false;
                        if self.check.take().is_some() {
                            self.restore_acm();
                        }
                    }
                    if !self.is_ready() && tag.is_none() {
                        self.device = DeviceState::Disconnected;
                    }
                    self.error = Some(message);
                }
            }
        }
    }

    fn on_measured(&mut self, tag: u64, measurement: Measurement) {
        let Some((pending_tag, purpose)) = self.pending else { return };
        if pending_tag != tag {
            return;
        }
        self.pending = None;
        match purpose {
            Purpose::Probe { requested } => {
                let insights = reading::explain(
                    &self.explain,
                    measurement.xyz,
                    requested,
                    self.white_reference,
                    self.measured_mode(),
                );
                self.probes.push(Probe {
                    requested,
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
        }
    }

    fn on_check_step(&mut self, xyz: Xyz) {
        let Some(run) = self.check.as_mut() else { return };
        run.results.push(xyz);
        run.step += 1;
        run.waiting = false;
        if run.step < CHECK_STEPS.len() {
            self.patch.color = CHECK_STEPS[run.step].1;
            run.measure_after = Instant::now() + Duration::from_millis(800);
            return;
        }
        let r = &run.results;
        // How far each primary moved when asked for a color twice as far out.
        let drift = |a: Xyz, b: Xyz| -> Option<f64> {
            let (a, b): (Xy, Xy) = (a.xy()?, b.xy()?);
            Some(a.to_uv().distance(b.to_uv()))
        };
        let primary_drift = match (drift(r[2], r[5]), drift(r[3], r[6]), drift(r[4], r[7])) {
            (Some(dr), Some(dg), Some(db)) => Some([dr, dg, db]),
            _ => None,
        };
        let check = DisplayCheck {
            white: r[0],
            black: r[1],
            red: r[5],
            green: r[6],
            blue: r[7],
            primary_drift,
            mode: run.mode,
        };
        self.white_reference = Some(check.white);
        self.last_check = Some(check);
        self.check = None;
        self.restore_acm();
        self.patch.color = PatchColor::ScRgb([1.0, 1.0, 1.0]);
    }

    /// Drive the display check and continuous mode forward.
    fn tick(&mut self, ctx: &egui::Context) {
        if let Some(run) = self.check.as_mut() {
            if !run.waiting && self.pending.is_none() {
                let now = Instant::now();
                if now >= run.measure_after {
                    run.waiting = true;
                    self.measure(Purpose::CheckStep);
                } else {
                    ctx.request_repaint_after(run.measure_after - now);
                }
            }
        } else if self.continuous && self.pending.is_none() && self.is_ready() {
            self.measure(Purpose::Probe {
                requested: self.current_request(),
            });
        }
    }

    fn run_tour(&mut self, ctx: &egui::Context) {
        let busy = self.is_measuring() || matches!(self.device, DeviceState::Busy(_));
        let ready = self.is_ready();
        let Some(tour) = self.tour.as_mut() else { return };
        match tour.tick(ctx, ready, busy) {
            TourAction::Wait => {}
            TourAction::Measure => self.measure(Purpose::Probe { requested: None }),
            TourAction::Show(tab) => self.tab = tab,
            TourAction::Quit => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
        }
    }

    // ----- layout --------------------------------------------------------

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.heading("colorprobe");
            ui.separator();
            for (tab, label) in [
                (Tab::Probe, "Probe"),
                (Tab::DisplayCheck, "Display check"),
                (Tab::Sensor, "Sensor"),
                (Tab::Learn, "Learn"),
            ] {
                ui.selectable_value(&mut self.tab, tab, label);
            }
            ui.separator();
            self.device_status(ui);
            ui.separator();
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

impl eframe::App for App {
    fn on_exit(&mut self) {
        // Never leave the user's display with ACM switched off.
        self.restore_acm();
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.handle_events();
        let ctx = ui.ctx().clone();
        self.tick(&ctx);
        self.patch.update(&ctx);
        if self.displays_checked.elapsed() > Duration::from_secs(3) {
            self.displays = platform::displays();
            self.displays_checked = Instant::now();
        }
        self.run_tour(&ctx);

        egui::Panel::top("top").show(ui, |ui| self.top_bar(ui));
        match self.tab {
            Tab::Probe => super::probe_tab::show(self, ui),
            Tab::DisplayCheck => super::check_tab::show(self, ui),
            Tab::Sensor => super::sensor_tab::show(self, ui),
            Tab::Learn => super::learn_tab::show(self, ui),
        }
    }
}
