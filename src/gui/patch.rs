//! The patch window, seen from the app: start it, tell it what to show, and
//! keep track of which display it is on and how Windows treats that display.
//!
//! The window itself is a separate process (see [`super::patch_window`]).
//! This module turns a [`PatchColor`] into the exact swapchain value:
//!
//! * 8-bit untagged requests go out as they are. Under ACM or HDR, Windows
//!   reads them as sRGB.
//! * Everything else goes out as scRGB. In HDR mode scRGB 1.0 means 80 cd/m²,
//!   so values are scaled by SDR white / 80 to keep 1.0 = SDR white.
//! * With [`Patch::convert`] on, and a display whose colors Windows doesn't
//!   manage, every request is converted with the display's profile and goes
//!   out as 8-bit values, as from a color-managed app.

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command as Process, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use crate::color::icc::IccProfile;
use crate::color::matrix_shaper::MatrixShaper;
use crate::color::patch_color::{PatchColor, StandardSpace};
use crate::platform::{self, ColorMode, DisplayInfo};

use super::patch_protocol::{Command, Report, SwapColor};

/// How often to re-read the display's color mode (the user may toggle HDR).
const DISPLAY_REFRESH: Duration = Duration::from_secs(2);
/// Time for the screen to settle after a color change, before measuring it.
pub const PATCH_SETTLE: Duration = Duration::from_millis(800);
/// How long after a reading to wait for word that something covered the
/// patch, which the window only notices with a small delay.
pub const COVER_NOTICE: Duration = Duration::from_millis(100);

/// Handy 8-bit presets: label and value.
pub const PRESETS_8BIT: &[(&str, [u8; 3])] = &[
    ("White", [255, 255, 255]),
    ("Red", [255, 0, 0]),
    ("Green", [0, 255, 0]),
    ("Blue", [0, 0, 255]),
    ("Cyan", [0, 255, 255]),
    ("Magenta", [255, 0, 255]),
    ("Yellow", [255, 255, 0]),
    ("Gray 75%", [191, 191, 191]),
    ("Gray 50%", [128, 128, 128]),
    ("Gray 25%", [64, 64, 64]),
    ("Gray 10%", [26, 26, 26]),
    ("Black", [0, 0, 0]),
];

/// Presets for the wide path, as encoded values in the chosen space.
pub const PRESETS_WIDE: &[(&str, [f64; 3])] = &[
    ("White", [1.0, 1.0, 1.0]),
    ("Red", [1.0, 0.0, 0.0]),
    ("Green", [0.0, 1.0, 0.0]),
    ("Blue", [0.0, 0.0, 1.0]),
    ("Cyan", [0.0, 1.0, 1.0]),
    ("Magenta", [1.0, 0.0, 1.0]),
    ("Yellow", [1.0, 1.0, 0.0]),
    ("Gray 50%", [0.5, 0.5, 0.5]),
    ("Black", [0.0, 0.0, 0.0]),
];

/// The exact swapchain value for a color on a display (`None` = unknown,
/// treated as SDR).
pub fn swap_color_for(color: PatchColor, display: Option<&DisplayInfo>) -> SwapColor {
    match color {
        PatchColor::Untagged8(rgb) => SwapColor::Srgb8(rgb),
        other => {
            let scale = display.map_or(1.0, DisplayInfo::scrgb_scale);
            SwapColor::ScRgb(other.to_scrgb().map(|v| (v * scale) as f32))
        }
    }
}

/// The running patch window process. Closed (and killed) when dropped.
pub struct PatchProcess {
    child: Child,
    stdin: ChildStdin,
    reports: Receiver<Report>,
    /// The color [`PatchProcess::show`] put on screen last.
    last_shown: Option<SwapColor>,
    /// What [`PatchProcess::undisturbed`] was told last.
    covered: Option<String>,
    was_covered: bool,
}

impl PatchProcess {
    /// Start the patch window. `repaint` is called whenever a report arrives.
    pub fn spawn(repaint: impl Fn() + Send + 'static) -> std::io::Result<PatchProcess> {
        let exe = std::env::current_exe()?;
        let mut cmd = Process::new(exe);
        cmd.arg("patch-window").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = cmd.spawn()?;
        let stdin = child.stdin.take().expect("piped stdin");
        let stdout = child.stdout.take().expect("piped stdout");
        let (tx, reports) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                if let Some(r) = Report::parse(&line) {
                    if tx.send(r).is_err() {
                        break;
                    }
                    repaint();
                }
            }
            // The process ended (closed, or crashed).
            let _ = tx.send(Report::Closed);
            repaint();
        });
        Ok(PatchProcess { child, stdin, reports, last_shown: None, covered: None, was_covered: false })
    }

    /// Send a command; false if the window has gone.
    pub fn send(&mut self, cmd: &Command) -> bool {
        writeln!(self.stdin, "{}", cmd.to_line()).and_then(|_| self.stdin.flush()).is_ok()
    }
}

impl PatchProcess {
    /// Show `color` and wait until it is on screen. False if that didn't
    /// happen within a few seconds, or the window has gone.
    pub fn show(&mut self, color: SwapColor) -> bool {
        const TIMEOUT: Duration = Duration::from_secs(5);
        if self.last_shown == Some(color) {
            return true;
        }
        if !self.send(&Command::Color(color)) {
            return false;
        }
        let start = Instant::now();
        while let Some(report) = self.recv_timeout(TIMEOUT.saturating_sub(start.elapsed())) {
            self.note(&report);
            match report {
                Report::Shown(shown) => {
                    self.last_shown = Some(shown);
                    if shown == color {
                        return true;
                    }
                }
                Report::Closed => return false,
                _ => {}
            }
        }
        false
    }

    fn note(&mut self, report: &Report) {
        match report {
            Report::Covered(by) => {
                self.covered = Some(by.clone());
                self.was_covered = true;
            }
            Report::Clear => self.covered = None,
            _ => {}
        }
    }

    /// Has the patch been in plain sight since this was last asked?
    pub fn undisturbed(&mut self) -> bool {
        while let Ok(report) = self.reports.try_recv() {
            self.note(&report);
        }
        !std::mem::replace(&mut self.was_covered, self.covered.is_some())
    }

    /// What hides the patch, as far as the window has said.
    pub fn covered(&self) -> Option<&str> {
        self.covered.as_deref()
    }

    /// Wait up to `timeout` for the next report.
    pub fn recv_timeout(&self, timeout: Duration) -> Option<Report> {
        self.reports.recv_timeout(timeout).ok()
    }
}

impl Drop for PatchProcess {
    fn drop(&mut self) {
        let _ = self.send(&Command::Quit);
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// A display's default profile, as color-managed apps use it.
pub struct AppProfile {
    pub name: String,
    /// What to convert with, or why that isn't possible.
    pub shaper: Result<MatrixShaper, String>,
    /// The profile also has a detailed table. Some apps use that instead of
    /// the simpler matrix and curves used here.
    pub has_table: bool,
}

impl AppProfile {
    /// The display's default profile, by name.
    fn name_for(device_name: &str) -> Option<String> {
        platform::profile_setup(device_name).and_then(|s| s.default_profile)
    }

    /// The display's default profile, loaded.
    pub fn default_for(device_name: &str) -> Option<AppProfile> {
        AppProfile::name_for(device_name).map(AppProfile::load)
    }

    fn load(name: String) -> AppProfile {
        let loaded = IccProfile::load(&platform::color_directory().join(&name)).map_err(|e| e.to_string());
        let has_table = loaded.as_ref().is_ok_and(|p| p.tags.iter().any(|t| t.starts_with("A2B") || t.starts_with("B2A")));
        let shaper = loaded.and_then(|p| p.shaper.ok_or_else(|| "it has no usable primaries and tone curves".to_owned()));
        AppProfile { name, shaper, has_table }
    }
}

/// State of the patch window.
#[derive(Default)]
pub struct Patch {
    /// Should the window be open? The UI sets this.
    pub open: bool,
    /// What it should show.
    pub color: PatchColor,
    process: Option<PatchProcess>,
    /// Last values sent, to avoid resending every frame.
    sent: Option<(SwapColor, String)>,
    /// The color the window says it is showing.
    shown: Option<SwapColor>,
    /// When the color on screen last changed (or the window moved to
    /// another display).
    changed_at: Option<Instant>,
    /// A reading is in progress: keep the color as it is until it is done.
    pub hold: bool,
    /// What hides the patch right now.
    pub covered: Option<String>,
    /// When something last hid it (still does, or just stopped).
    covered_at: Option<Instant>,
    /// A run is going on: the window should put itself back if hidden.
    pub guard: bool,
    guard_sent: bool,
    /// GDI name of the monitor the window is on.
    monitor: Option<String>,
    /// How Windows treats that monitor.
    pub display: Option<DisplayInfo>,
    display_checked: Option<Instant>,
    /// Convert colors with the display's profile where Windows doesn't.
    pub convert: bool,
    /// The display's default profile. Only read where Windows doesn't manage
    /// colors; `None` if there is none.
    pub profile: Option<AppProfile>,
    /// Whether the GPU can present scRGB; `None` until the window reports.
    pub scrgb_supported: Option<bool>,
    pub fullscreen: bool,
    pub error: Option<String>,
}


impl Patch {
    /// The exact value for the swapchain, given the display's mode.
    pub fn swap_color(&self) -> SwapColor {
        match self.converter() {
            Some(shaper) => SwapColor::Srgb8(shaper.convert(self.color)),
            None => swap_color_for(self.color, self.display.as_ref()),
        }
    }

    /// Has the requested color been on screen long enough to measure? Always
    /// true with the window closed: then another app shows the color.
    pub fn is_settled(&self) -> bool {
        !self.open
            || (self.shown == Some(self.swap_color())
                && self.changed_at.is_some_and(|t| t.elapsed() >= PATCH_SETTLE)
                && self.covered.is_none()
                && self.covered_at.is_none_or(|t| t.elapsed() >= PATCH_SETTLE))
    }

    /// Has anything hidden the patch since `start`?
    pub fn covered_since(&mut self, start: Instant) -> bool {
        self.read_reports();
        self.open && (self.covered.is_some() || self.covered_at.is_some_and(|t| t >= start))
    }

    /// Is the patch on a display whose colors Windows leaves alone?
    pub fn display_is_unmanaged(&self) -> bool {
        self.display.as_ref().is_some_and(|d| d.mode == ColorMode::Sdr)
    }

    /// What colors are being converted with right now, if they are.
    fn converter(&self) -> Option<&MatrixShaper> {
        if !self.convert || !self.display_is_unmanaged() {
            return None;
        }
        self.profile.as_ref()?.shaper.as_ref().ok()
    }

    /// Are colors being converted with the display's profile right now?
    pub fn is_converting(&self) -> bool {
        self.converter().is_some()
    }

    /// Switch between the 8-bit and the scRGB path, keeping the color roughly the same.
    pub fn set_wide(&mut self, wide: bool) {
        self.color = match (wide, self.color) {
            (true, PatchColor::Untagged8(rgb)) => PatchColor::Encoded {
                space: StandardSpace::Srgb,
                rgb: rgb.map(|v| f64::from(v) / 255.0),
            },
            (false, c) if !c.is_untagged() => PatchColor::Untagged8(c.preview_srgb8()),
            (_, c) => c,
        };
    }

    /// Keep the window process in step with `open` and `color`. Call once per frame.
    pub fn update(&mut self, ctx: &egui::Context) {
        if !self.open {
            if self.process.take().is_some() {
                self.reset_window_state();
            }
            return;
        }
        if self.process.is_none() {
            let ctx = ctx.clone();
            match PatchProcess::spawn(move || ctx.request_repaint()) {
                Ok(p) => {
                    self.process = Some(p);
                    self.error = None;
                }
                Err(e) => {
                    self.error = Some(format!("Could not start the patch window: {e}"));
                    self.open = false;
                    return;
                }
            }
        }
        self.read_reports();
        self.refresh_display();
        self.send_changes();
    }

    /// Ask the window to enter or leave fullscreen.
    pub fn set_fullscreen(&mut self, on: bool) {
        if let Some(p) = &mut self.process {
            p.send(&Command::Fullscreen(on));
        }
    }

    /// Re-read the display's color mode on the next update (after a mode change).
    pub fn refresh_display_soon(&mut self) {
        self.display_checked = None;
    }

    fn reset_window_state(&mut self) {
        self.sent = None;
        self.shown = None;
        self.covered = None;
        self.covered_at = None;
        self.guard_sent = false;
        self.monitor = None;
        self.display = None;
        self.profile = None;
        self.fullscreen = false;
    }

    fn read_reports(&mut self) {
        let Some(p) = &self.process else { return };
        let reports: Vec<Report> = p.reports.try_iter().collect();
        for r in reports {
            match r {
                Report::Ready { scrgb_supported, .. } => self.scrgb_supported = Some(scrgb_supported),
                Report::Monitor(name) => {
                    self.monitor = Some(name);
                    self.changed_at = Some(Instant::now());
                    self.display_checked = None;
                }
                Report::Shown(color) => {
                    self.shown = Some(color);
                    self.changed_at = Some(Instant::now());
                }
                Report::Covered(by) => {
                    self.covered = Some(by);
                    self.covered_at = Some(Instant::now());
                }
                Report::Clear => {
                    self.covered = None;
                    self.covered_at = Some(Instant::now());
                }
                Report::Fullscreen(on) => self.fullscreen = on,
                Report::Error(e) => self.error = Some(format!("Patch window: {e}")),
                Report::Closed => {
                    self.open = false;
                    self.process = None;
                    self.reset_window_state();
                    return;
                }
            }
        }
    }

    fn refresh_display(&mut self) {
        let due = self.display_checked.is_none_or(|t| t.elapsed() >= DISPLAY_REFRESH);
        if let (true, Some(name)) = (due, &self.monitor) {
            self.display = platform::display_named(name);
            self.display_checked = Some(Instant::now());
            self.refresh_profile();
        }
    }

    /// Load the display's default profile if it isn't the one already loaded.
    fn refresh_profile(&mut self) {
        let device = self.display.as_ref().filter(|d| d.mode == ColorMode::Sdr).map(|d| &d.device_name);
        let name = device.and_then(|d| AppProfile::name_for(d));
        if name.as_ref() != self.profile.as_ref().map(|p| &p.name) {
            self.profile = name.map(AppProfile::load);
        }
    }

    fn send_changes(&mut self) {
        if self.guard != self.guard_sent
            && let Some(p) = &mut self.process
            && p.send(&Command::Guard(self.guard))
        {
            self.guard_sent = self.guard;
        }
        let how = if self.is_converting() { ", converted with the display's profile" } else { "" };
        let wanted = (self.swap_color(), format!("colorprobe patch — {}{how}", self.color.label()));
        if self.hold || self.sent.as_ref() == Some(&wanted) {
            return;
        }
        let Some(p) = &mut self.process else { return };
        let ok = p.send(&Command::Title(wanted.1.clone())) && p.send(&Command::Color(wanted.0));
        if ok {
            self.sent = Some(wanted);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_color_is_not_settled_until_shown_for_a_while() {
        let color = PatchColor::Untagged8([10, 20, 30]);
        let shown = |color, ago| Patch {
            open: true,
            color: PatchColor::Untagged8([10, 20, 30]),
            shown: Some(swap_color_for(color, None)),
            changed_at: Instant::now().checked_sub(ago),
            ..Patch::default()
        };
        assert!(shown(color, PATCH_SETTLE).is_settled());
        assert!(!shown(color, PATCH_SETTLE / 2).is_settled());
        // The window still shows the previous color.
        assert!(!shown(PatchColor::Untagged8([255; 3]), PATCH_SETTLE * 2).is_settled());
        // Something is in front of it, or was a moment ago.
        let covered = Patch { covered: Some("behind a window".into()), ..shown(color, PATCH_SETTLE) };
        assert!(!covered.is_settled());
        let just_cleared = Patch { covered_at: Some(Instant::now()), ..shown(color, PATCH_SETTLE) };
        assert!(!just_cleared.is_settled());
        // No patch window: another app shows the color.
        assert!(Patch::default().is_settled());
    }
}
