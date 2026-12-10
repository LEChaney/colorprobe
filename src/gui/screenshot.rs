//! Saving the window as a PNG, and an automatic "tour" that captures each tab.
//!
//! Screenshots come from egui's own framebuffer, so they show only this
//! app's window, never anything else on the screen.
//!
//! The tour is for documentation and testing: run with
//! `COLORPROBE_TOUR=<folder>` and the app takes one reading (if an instrument
//! is connected), saves `probe.png`, `display-check.png`, `room-light.png`,
//! `sensor.png`, `spaces.png` and `learn.png` into the folder, then quits.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use egui::ColorImage;

use super::app::Tab;

/// Write an egui image to a PNG file.
pub fn save_png(image: &ColorImage, path: &Path) -> Result<(), image::ImageError> {
    let [w, h] = image.resolution();
    let bytes: Vec<u8> = image.pixels().iter().flat_map(|c| c.to_array()).collect();
    image::save_buffer(path, &bytes, w as u32, h as u32, image::ExtendedColorType::Rgba8)
}

/// Ask egui for a screenshot of the next frame and save it to `path`.
pub fn request_save(ctx: &egui::Context, path: PathBuf, done: Arc<Mutex<Option<String>>>) {
    ctx.request_screenshot(move |image| {
        let message = match save_png(&image, &path) {
            Ok(()) => format!("Saved {}", path.display()),
            Err(e) => format!("Could not save screenshot: {e}"),
        };
        *done.lock().expect("lock") = Some(message);
    });
}

/// State of the automatic tour.
pub struct Tour {
    dir: PathBuf,
    step: usize,
    next_at: Instant,
    measured: bool,
    status: Arc<Mutex<Option<String>>>,
}

const TOUR: [(Tab, &str); 7] = [
    (Tab::Probe, "probe.png"),
    (Tab::DisplayCheck, "display-check.png"),
    (Tab::Ambient, "room-light.png"),
    (Tab::Sensor, "sensor.png"),
    (Tab::Spaces, "spaces.png"),
    (Tab::Web, "web-probe.png"),
    (Tab::Learn, "learn.png"),
];

/// What the app should do this frame on behalf of the tour.
pub enum TourAction {
    Wait,
    Measure,
    Show(Tab),
    Quit,
}

impl Tour {
    /// Start a tour if `COLORPROBE_TOUR` is set.
    pub fn from_env() -> Option<Tour> {
        let dir = PathBuf::from(std::env::var_os("COLORPROBE_TOUR")?);
        std::fs::create_dir_all(&dir).ok()?;
        Some(Tour {
            dir,
            step: 0,
            next_at: Instant::now() + Duration::from_secs(2),
            measured: false,
            status: Arc::new(Mutex::new(None)),
        })
    }

    /// Advance. `ready` = instrument connected; `busy` = a reading is running.
    pub fn tick(&mut self, ctx: &egui::Context, ready: bool, busy: bool) -> TourAction {
        ctx.request_repaint_after(Duration::from_millis(100));
        if busy || Instant::now() < self.next_at {
            return TourAction::Wait;
        }
        if ready && !self.measured {
            self.measured = true;
            self.next_at = Instant::now() + Duration::from_millis(500);
            return TourAction::Measure;
        }
        // Each tab gets two phases: show it, then (a second later) capture it.
        let tab_index = self.step / 2;
        if tab_index >= TOUR.len() {
            return TourAction::Quit;
        }
        let (tab, file) = TOUR[tab_index];
        self.next_at = Instant::now() + Duration::from_millis(1200);
        self.step += 1;
        if self.step.is_multiple_of(2) {
            request_save(ctx, self.dir.join(file), self.status.clone());
        }
        TourAction::Show(tab)
    }
}
